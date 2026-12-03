//! Exact vector search over persisted vector postings.

#![warn(missing_docs)]

use std::sync::Arc;

use datastreamdb_posting::{PostingError, mem::IterateDiskArgs};
use datastreamdb_proto::{
    DirectedEdge, EdgeOp, List as ProtoList, TaskQuery, TaskResult, ValType, VectorScore,
};
use datastreamdb_types::{TypeId, Value, bytes_as_float_array};

use crate::context::{FunctionContext, QueryState, VectorMetric};
use crate::errors::{Result, TaskError};
use crate::hnsw::{self, HnswIndex};

impl QueryState {
    /// Performs exact nearest-neighbor search for a `similar_to` task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError`] if persisted vector data is malformed or storage
    /// cannot be read.
    pub(crate) fn handle_similar_to(
        &self,
        query: &TaskQuery,
        source: &FunctionContext,
        out: &mut TaskResult,
    ) -> Result<()> {
        let attr = query.attr.clone();
        if source.vector_ef.is_some()
            && source.vector_distance_threshold.is_none()
            && query.uid_list.is_none()
        {
            return self.handle_hnsw_search(query, source, out, &attr);
        }
        let prefix = datastreamdb_x::parse(&datastreamdb_x::data_key(&attr, 1))?.data_prefix();
        let allowed = query.uid_list.as_ref().map(|uids| {
            uids.uids
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
        });
        let mut ranked = Vec::new();
        let mut candidates = 0u64;
        let mut args = IterateDiskArgs {
            prefix,
            read_ts: query.read_ts,
            reverse: false,
            start_key: Vec::new(),
            check_inclusion: None,
            function: &mut |list, parsed| {
                if allowed
                    .as_ref()
                    .is_some_and(|uids| !uids.contains(&parsed.uid))
                {
                    return Ok(());
                }
                let value = match list.value(query.read_ts) {
                    Ok(value) => value,
                    Err(PostingError::NoValue) => return Ok(()),
                    Err(err) => return Err(err),
                };
                if value.tid != TypeId::VFloat {
                    return Err(PostingError::Corrupt(format!(
                        "vector predicate {} contains a non-vector value",
                        datastreamdb_x::parse_attr(&attr)
                    )));
                }
                let Value::Binary(bytes) = value.value else {
                    return Err(PostingError::Corrupt(format!(
                        "vector predicate {} contains invalid vector encoding",
                        datastreamdb_x::parse_attr(&attr)
                    )));
                };
                if bytes.len() != source.vector_query.len() * std::mem::size_of::<f32>() {
                    return Err(PostingError::Corrupt(format!(
                        "vector predicate {} contains malformed float32 encoding",
                        datastreamdb_x::parse_attr(&attr)
                    )));
                }
                let vector = bytes_as_float_array(&bytes);
                if vector.len() != source.vector_query.len()
                    || vector.iter().any(|value| !value.is_finite())
                {
                    return Err(PostingError::Corrupt(format!(
                        "vector predicate {} contains malformed vector data",
                        datastreamdb_x::parse_attr(&attr)
                    )));
                }
                let distance = vector_distance(&source.vector_query, &vector, source.vector_metric)
                    .map_err(|error| PostingError::Corrupt(error.to_string()))?;
                candidates = candidates.saturating_add(1);
                if source
                    .vector_distance_threshold
                    .is_none_or(|threshold| distance <= threshold)
                {
                    ranked.push((parsed.uid, distance));
                }
                Ok(())
            },
        };
        self.engine
            .memory()
            .iterate_disk(self.engine.store(), &mut args)?;
        ranked.sort_by(|(uid_a, distance_a), (uid_b, distance_b)| {
            distance_a
                .total_cmp(distance_b)
                .then_with(|| uid_a.cmp(uid_b))
        });
        set_ranked_results(out, &ranked);
        out.vector_metrics
            .insert("exact_candidates".to_owned(), candidates);
        out.vector_metrics.insert(
            "requested_limit".to_owned(),
            u64::try_from(source.vector_limit).unwrap_or(u64::MAX),
        );
        if let Some(ef) = source.vector_ef {
            out.vector_metrics.insert(
                "requested_ef".to_owned(),
                u64::try_from(ef).unwrap_or(u64::MAX),
            );
        }
        Ok(())
    }

    fn handle_hnsw_search(
        &self,
        query: &TaskQuery,
        source: &FunctionContext,
        out: &mut TaskResult,
        attr: &str,
    ) -> Result<()> {
        let (dimension, max_elements, ef_construction, max_layers) =
            hnsw_schema_options(&self.engine, attr)?;
        let options = hnsw::HnswOptions {
            dimension,
            metric: source.vector_metric,
            max_elements,
            ef_construction,
            max_layers,
        };
        let generation = read_generation(&self.engine, attr, query.read_ts)?;
        let mut rebuilt = false;
        let index = if let Some(index) = hnsw::cached(&self.engine, attr, generation, options) {
            index
        } else {
            let persisted = read_sidecar(
                &self.engine,
                attr,
                datastreamdb_tok::index::VEC_ENTRY,
                query.read_ts,
            )?;
            let restored = persisted
                .as_deref()
                .map(serde_json::from_slice::<HnswIndex>)
                .transpose()
                .map_err(|error| {
                    TaskError::Posting(PostingError::Corrupt(format!(
                        "invalid HNSW sidecar for {}: {error}",
                        datastreamdb_x::parse_attr(attr)
                    )))
                })?;
            if let Some(index) = &restored {
                index.validate().map_err(|error| {
                    TaskError::Posting(PostingError::Corrupt(format!(
                        "invalid HNSW sidecar for {}: {error}",
                        datastreamdb_x::parse_attr(attr)
                    )))
                })?;
            }
            if let Some(index) = restored.filter(|index| index.matches(generation, options)) {
                let index = Arc::new(index);
                hnsw::cache_index(&self.engine, attr, generation, index.clone());
                index
            } else {
                rebuilt = true;
                let entries = collect_vectors(&self.engine, attr, query.read_ts, dimension)?;
                let index = Arc::new(
                    HnswIndex::build(entries, generation, options).map_err(TaskError::Invalid)?,
                );
                let bytes = serde_json::to_vec(index.as_ref()).map_err(|error| {
                    TaskError::Invalid(format!("failed to serialize HNSW index: {error}"))
                })?;
                write_sidecar(
                    &self.engine,
                    attr,
                    datastreamdb_tok::index::VEC_ENTRY,
                    &bytes,
                )?;
                hnsw::cache_index(&self.engine, attr, generation, index.clone());
                index
            }
        };
        let ef_search = source.vector_ef.unwrap_or(source.vector_limit);
        let ranked = index
            .search(&source.vector_query, source.vector_limit, ef_search)
            .map_err(TaskError::Invalid)?;
        set_ranked_results(out, &ranked);
        out.vector_metrics
            .insert("hnsw_candidates".to_owned(), ranked.len() as u64);
        out.vector_metrics.insert(
            "requested_limit".to_owned(),
            u64::try_from(source.vector_limit).unwrap_or(u64::MAX),
        );
        out.vector_metrics.insert(
            "requested_ef".to_owned(),
            u64::try_from(ef_search).unwrap_or(u64::MAX),
        );
        out.vector_metrics
            .insert("index_rebuilt".to_owned(), u64::from(rebuilt));
        Ok(())
    }
}

fn set_ranked_results(out: &mut TaskResult, ranked: &[(u64, f64)]) {
    out.uid_matrix.push(ProtoList {
        uids: ranked.iter().map(|(uid, _)| *uid).collect(),
    });
    out.vector_scores = ranked
        .iter()
        .map(|(uid, distance)| VectorScore {
            uid: *uid,
            distance: *distance,
        })
        .collect();
}

fn hnsw_schema_options(
    engine: &Arc<datastreamdb_posting::PostingEngine>,
    attr: &str,
) -> Result<(usize, usize, usize, usize)> {
    let definition = engine
        .schema()
        .get(attr, false)
        .ok_or_else(|| TaskError::Invalid(format!("vector predicate {attr:?} is not defined")))?;
    let spec = definition
        .index_specs
        .iter()
        .find(|spec| spec.name == "hnsw")
        .ok_or_else(|| TaskError::Invalid(format!("vector predicate {attr:?} requires HNSW")))?;
    let option = |key: &str| {
        spec.options
            .iter()
            .find(|option| option.key == key)
            .map(|option| option.value.as_str())
    };
    let parse_option = |key: &str, default: usize| -> Result<usize> {
        option(key)
            .map_or_else(
                || Ok(default),
                |value| {
                    value.parse::<usize>().map_err(|_| {
                        TaskError::Invalid(format!(
                            "HNSW option {key} for {} must be a positive integer",
                            datastreamdb_x::parse_attr(attr)
                        ))
                    })
                },
            )
            .and_then(|value| {
                (value > 0).then_some(value).ok_or_else(|| {
                    TaskError::Invalid(format!(
                        "HNSW option {key} for {} must be a positive integer",
                        datastreamdb_x::parse_attr(attr)
                    ))
                })
            })
    };
    let dimension = parse_option("dimension", 0)?;
    let max_elements = parse_option("maxElements", 1_000_000)?;
    let ef_construction = parse_option("efConstruction", 200)?;
    let max_layers = parse_option("maxLayers", 16)?;
    Ok((dimension, max_elements, ef_construction, max_layers))
}

fn collect_vectors(
    engine: &Arc<datastreamdb_posting::PostingEngine>,
    attr: &str,
    read_ts: u64,
    dimension: usize,
) -> Result<Vec<(u64, Vec<f32>)>> {
    let prefix = datastreamdb_x::parse(&datastreamdb_x::data_key(attr, 1))?.data_prefix();
    let mut entries = Vec::new();
    let mut args = IterateDiskArgs {
        prefix,
        read_ts,
        reverse: false,
        start_key: Vec::new(),
        check_inclusion: None,
        function: &mut |list, parsed| {
            let value = match list.value(read_ts) {
                Ok(value) => value,
                Err(PostingError::NoValue) => return Ok(()),
                Err(err) => return Err(err),
            };
            if value.tid != TypeId::VFloat {
                return Err(PostingError::Corrupt(format!(
                    "vector predicate {} contains a non-vector value",
                    datastreamdb_x::parse_attr(attr)
                )));
            }
            let Value::Binary(bytes) = value.value else {
                return Err(PostingError::Corrupt(format!(
                    "vector predicate {} contains invalid vector encoding",
                    datastreamdb_x::parse_attr(attr)
                )));
            };
            if bytes.len() != dimension * std::mem::size_of::<f32>() {
                return Err(PostingError::Corrupt(format!(
                    "vector predicate {} contains malformed float32 encoding",
                    datastreamdb_x::parse_attr(attr)
                )));
            }
            let vector = bytes_as_float_array(&bytes);
            if vector.len() != dimension || vector.iter().any(|value| !value.is_finite()) {
                return Err(PostingError::Corrupt(format!(
                    "vector predicate {} contains malformed vector data",
                    datastreamdb_x::parse_attr(attr)
                )));
            }
            entries.push((parsed.uid, vector));
            Ok(())
        },
    };
    engine.memory().iterate_disk(engine.store(), &mut args)?;
    entries.sort_by_key(|(uid, _)| *uid);
    Ok(entries)
}

fn read_generation(
    engine: &Arc<datastreamdb_posting::PostingEngine>,
    attr: &str,
    read_ts: u64,
) -> Result<u64> {
    let Some(bytes) = read_sidecar(engine, attr, datastreamdb_tok::index::VEC_DEAD, read_ts)?
    else {
        return Ok(0);
    };
    if bytes.len() != std::mem::size_of::<u64>() {
        return Err(TaskError::Posting(PostingError::Corrupt(format!(
            "invalid HNSW generation marker for {}",
            datastreamdb_x::parse_attr(attr)
        ))));
    }
    let raw: [u8; 8] = bytes.as_slice().try_into().map_err(|_| {
        TaskError::Posting(PostingError::Corrupt(
            "invalid HNSW generation marker".to_owned(),
        ))
    })?;
    Ok(u64::from_be_bytes(raw))
}

fn read_sidecar(
    engine: &Arc<datastreamdb_posting::PostingEngine>,
    attr: &str,
    suffix: &str,
    read_ts: u64,
) -> Result<Option<Vec<u8>>> {
    let sidecar_attr = format!("{attr}{suffix}");
    let key = datastreamdb_x::data_key(&sidecar_attr, 1);
    let list = engine.get_list(&key, read_ts)?;
    match list.value(read_ts) {
        Ok(value) if value.tid == TypeId::Binary => match value.value {
            Value::Binary(bytes) => Ok(Some(bytes)),
            _ => Err(TaskError::Posting(PostingError::Corrupt(format!(
                "invalid vector sidecar encoding for {}",
                datastreamdb_x::parse_attr(attr)
            )))),
        },
        Ok(_) => Err(TaskError::Posting(PostingError::Corrupt(format!(
            "invalid vector sidecar type for {}",
            datastreamdb_x::parse_attr(attr)
        )))),
        Err(PostingError::NoValue) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write_sidecar(
    engine: &Arc<datastreamdb_posting::PostingEngine>,
    attr: &str,
    suffix: &str,
    bytes: &[u8],
) -> Result<()> {
    let sidecar_attr = format!("{attr}{suffix}");
    let key = datastreamdb_x::data_key(&sidecar_attr, 1);
    let txn = engine.begin();
    let list = txn.get(&key)?;
    let mut edge = DirectedEdge {
        entity: 1,
        attr: sidecar_attr,
        op: EdgeOp::Ovr as i32,
        value_type: ValType::Binary as i32,
        value: bytes.to_vec(),
        ..DirectedEdge::default()
    };
    let conflict = list.add_mutation(txn.start_ts(), &mut edge, engine.schema())?;
    txn.add_conflict_key(conflict);
    engine.commit(&txn)?;
    Ok(())
}

fn vector_distance(query: &[f32], candidate: &[f32], metric: VectorMetric) -> Result<f64> {
    match metric {
        VectorMetric::Cosine => {
            let mut dot = 0.0f64;
            let mut query_norm = 0.0f64;
            let mut candidate_norm = 0.0f64;
            for (query, candidate) in query.iter().zip(candidate) {
                let query = f64::from(*query);
                let candidate = f64::from(*candidate);
                dot += query * candidate;
                query_norm += query * query;
                candidate_norm += candidate * candidate;
            }
            if query_norm == 0.0 || candidate_norm == 0.0 {
                return Err(TaskError::Invalid(
                    "cosine similarity is undefined for zero vectors".to_owned(),
                ));
            }
            Ok(1.0 - dot / (query_norm.sqrt() * candidate_norm.sqrt()))
        }
        VectorMetric::DotProduct => Ok(-query
            .iter()
            .zip(candidate)
            .map(|(query, candidate)| f64::from(*query) * f64::from(*candidate))
            .sum::<f64>()),
        VectorMetric::Euclidean => Ok(query
            .iter()
            .zip(candidate)
            .map(|(query, candidate)| {
                let delta = f64::from(*query) - f64::from(*candidate);
                delta * delta
            })
            .sum::<f64>()
            .sqrt()),
    }
}
