//! Persistent, deterministic HNSW graph representation and search.

#![warn(missing_docs)]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock, Weak};

use datastreamdb_posting::PostingEngine;
use serde::{Deserialize, Serialize};

use crate::context::VectorMetric;

const FORMAT_VERSION: u8 = 1;
const DEFAULT_M: usize = 16;
const MAX_HNSW_LEVEL: usize = 32;

#[derive(Clone, Copy)]
pub(super) struct HnswOptions {
    pub(super) dimension: usize,
    pub(super) metric: VectorMetric,
    pub(super) max_elements: usize,
    pub(super) ef_construction: usize,
    pub(super) max_layers: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct HnswIndex {
    version: u8,
    dimension: usize,
    metric: VectorMetric,
    generation: u64,
    max_elements: usize,
    ef_construction: usize,
    max_layers: usize,
    max_neighbors: usize,
    max_level: usize,
    entry_point: Option<usize>,
    nodes: Vec<Node>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Node {
    uid: u64,
    vector: Vec<f32>,
    level: usize,
    links: Vec<Vec<usize>>,
}

impl HnswIndex {
    pub(super) fn build(
        entries: Vec<(u64, Vec<f32>)>,
        generation: u64,
        options: HnswOptions,
    ) -> Result<Self, String> {
        let mut index = Self {
            version: FORMAT_VERSION,
            dimension: options.dimension,
            metric: options.metric,
            generation,
            max_elements: options.max_elements,
            ef_construction: options.ef_construction.max(DEFAULT_M),
            max_layers: options.max_layers,
            max_neighbors: DEFAULT_M,
            max_level: 0,
            entry_point: None,
            nodes: Vec::with_capacity(entries.len()),
        };
        if entries.len() > options.max_elements {
            return Err(format!(
                "HNSW maxElements is {}, but the predicate contains {} vectors",
                options.max_elements,
                entries.len()
            ));
        }
        let max_layers = options.max_layers.clamp(1, MAX_HNSW_LEVEL);
        index.max_layers = max_layers;
        for (uid, vector) in entries {
            if vector.len() != options.dimension || vector.iter().any(|value| !value.is_finite()) {
                return Err(format!("invalid vector stored for UID {uid}"));
            }
            let level = random_level(uid, max_layers);
            index.insert(
                Node {
                    uid,
                    vector,
                    level,
                    links: vec![Vec::new(); level + 1],
                },
                options.ef_construction.max(DEFAULT_M),
            )?;
        }
        Ok(index)
    }

    pub(super) fn matches(&self, generation: u64, options: HnswOptions) -> bool {
        self.version == FORMAT_VERSION
            && self.dimension == options.dimension
            && self.metric == options.metric
            && self.generation == generation
            && self.max_elements == options.max_elements
            && self.ef_construction == options.ef_construction.max(DEFAULT_M)
            && self.max_layers == options.max_layers.clamp(1, MAX_HNSW_LEVEL)
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if self.version != FORMAT_VERSION {
            return Err(format!("unsupported HNSW sidecar version {}", self.version));
        }
        if self.dimension == 0 || self.max_elements == 0 || self.max_neighbors == 0 {
            return Err("invalid HNSW sidecar configuration".to_owned());
        }
        if self.nodes.len() > self.max_elements {
            return Err("HNSW sidecar exceeds its maxElements setting".to_owned());
        }
        if self.max_level >= self.max_layers {
            return Err("HNSW sidecar level exceeds its maxLayers setting".to_owned());
        }
        let mut uids = HashSet::with_capacity(self.nodes.len());
        for (index, node) in self.nodes.iter().enumerate() {
            if !uids.insert(node.uid)
                || node.vector.len() != self.dimension
                || node.vector.iter().any(|value| !value.is_finite())
                || node.level >= self.max_layers
                || node.links.len() != node.level + 1
            {
                return Err("invalid HNSW node data".to_owned());
            }
            for (level, links) in node.links.iter().enumerate() {
                if links.len() > self.max_neighbors
                    || links.iter().any(|neighbor| {
                        *neighbor >= self.nodes.len()
                            || *neighbor == index
                            || self.nodes[*neighbor].level < level
                    })
                {
                    return Err("invalid HNSW neighbor links".to_owned());
                }
            }
        }
        match self.entry_point {
            Some(entry)
                if entry < self.nodes.len() && self.nodes[entry].level == self.max_level => {}
            None if self.nodes.is_empty() && self.max_level == 0 => {}
            _ => return Err("invalid HNSW entry point".to_owned()),
        }
        if self.nodes.iter().map(|node| node.level).max().unwrap_or(0) != self.max_level {
            return Err("invalid HNSW maximum level".to_owned());
        }
        Ok(())
    }

    pub(super) fn search(
        &self,
        query: &[f32],
        limit: usize,
        ef_search: usize,
    ) -> Result<Vec<(u64, f64)>, String> {
        if query.len() != self.dimension {
            return Err(format!(
                "HNSW query has {} dimensions; expected {}",
                query.len(),
                self.dimension
            ));
        }
        let Some(mut entry) = self.entry_point else {
            return Ok(Vec::new());
        };
        let mut distance = self.distance(query, &self.nodes[entry].vector)?;
        for level in (1..=self.max_level).rev() {
            loop {
                let mut improved = false;
                for neighbor in &self.nodes[entry].links[level] {
                    let candidate_distance = self.distance(query, &self.nodes[*neighbor].vector)?;
                    if (candidate_distance, self.nodes[*neighbor].uid)
                        < (distance, self.nodes[entry].uid)
                    {
                        entry = *neighbor;
                        distance = candidate_distance;
                        improved = true;
                    }
                }
                if !improved {
                    break;
                }
            }
        }
        let ef = ef_search.max(limit).max(1).min(self.nodes.len());
        Ok(self
            .search_layer(query, &[entry], ef, 0)?
            .into_iter()
            .take(limit)
            .map(|(index, distance)| (self.nodes[index].uid, distance))
            .collect())
    }

    fn insert(&mut self, node: Node, ef_construction: usize) -> Result<(), String> {
        let Some(mut entry) = self.entry_point else {
            self.max_level = node.level;
            self.nodes.push(node);
            self.entry_point = Some(0);
            return Ok(());
        };
        let mut entry_distance = self.distance(&node.vector, &self.nodes[entry].vector)?;
        for level in (node.level + 1..=self.max_level).rev() {
            (entry, entry_distance) =
                self.greedy_search(&node.vector, entry, entry_distance, level)?;
        }

        let node_idx = self.nodes.len();
        let node_level = node.level;
        self.nodes.push(node);
        let highest_shared_level = node_level.min(self.max_level);
        for level in (0..=highest_shared_level).rev() {
            let candidates = self.search_layer(
                &self.nodes[node_idx].vector,
                &[entry],
                ef_construction,
                level,
            )?;
            let neighbors = candidates
                .iter()
                .take(self.max_neighbors)
                .map(|(idx, _)| *idx)
                .collect::<Vec<_>>();
            self.nodes[node_idx].links[level].clone_from(&neighbors);
            for neighbor in neighbors {
                self.nodes[neighbor].links[level].push(node_idx);
                self.prune_links(neighbor, level)?;
            }
            if let Some((next_entry, _)) = candidates.first() {
                entry = *next_entry;
            }
        }
        if node_level > self.max_level {
            self.entry_point = Some(node_idx);
            self.max_level = node_level;
        }
        Ok(())
    }

    fn greedy_search(
        &self,
        query: &[f32],
        mut entry: usize,
        mut distance: f64,
        level: usize,
    ) -> Result<(usize, f64), String> {
        loop {
            let mut improved = false;
            for neighbor in &self.nodes[entry].links[level] {
                let candidate_distance = self.distance(query, &self.nodes[*neighbor].vector)?;
                if (candidate_distance, self.nodes[*neighbor].uid)
                    < (distance, self.nodes[entry].uid)
                {
                    entry = *neighbor;
                    distance = candidate_distance;
                    improved = true;
                }
            }
            if !improved {
                return Ok((entry, distance));
            }
        }
    }

    fn search_layer(
        &self,
        query: &[f32],
        entries: &[usize],
        ef: usize,
        level: usize,
    ) -> Result<Vec<(usize, f64)>, String> {
        let mut visited = HashSet::new();
        let mut candidates = Vec::new();
        let mut results = Vec::new();
        for entry in entries {
            let distance = self.distance(query, &self.nodes[*entry].vector)?;
            visited.insert(*entry);
            candidates.push((*entry, distance));
            results.push((*entry, distance));
        }
        sort_by_distance(&self.nodes, &mut candidates);
        sort_by_distance(&self.nodes, &mut results);

        while !candidates.is_empty() {
            let (current, current_distance) = candidates.remove(0);
            if results.len() >= ef
                && current_distance > results.last().map_or(f64::INFINITY, |item| item.1)
            {
                break;
            }
            for neighbor in &self.nodes[current].links[level] {
                if !visited.insert(*neighbor) {
                    continue;
                }
                let distance = self.distance(query, &self.nodes[*neighbor].vector)?;
                let worst = results.last().map_or(f64::INFINITY, |item| item.1);
                if results.len() < ef || distance < worst {
                    candidates.push((*neighbor, distance));
                    results.push((*neighbor, distance));
                    sort_by_distance(&self.nodes, &mut candidates);
                    sort_by_distance(&self.nodes, &mut results);
                    results.truncate(ef);
                }
            }
        }
        Ok(results)
    }

    fn prune_links(&mut self, node_idx: usize, level: usize) -> Result<(), String> {
        let node_vector = self.nodes[node_idx].vector.clone();
        let mut links = self.nodes[node_idx].links[level]
            .iter()
            .map(|neighbor| {
                self.distance(&node_vector, &self.nodes[*neighbor].vector)
                    .map(|distance| (*neighbor, distance))
            })
            .collect::<Result<Vec<_>, _>>()?;
        sort_by_distance(&self.nodes, &mut links);
        links.truncate(self.max_neighbors);
        self.nodes[node_idx].links[level] = links.into_iter().map(|(idx, _)| idx).collect();
        Ok(())
    }

    fn distance(&self, left: &[f32], right: &[f32]) -> Result<f64, String> {
        if left.len() != right.len() {
            return Err("vector dimension mismatch in HNSW graph".to_owned());
        }
        match self.metric {
            VectorMetric::Cosine => {
                let mut dot = 0.0;
                let mut left_norm = 0.0;
                let mut right_norm = 0.0;
                for (left, right) in left.iter().zip(right) {
                    let left = f64::from(*left);
                    let right = f64::from(*right);
                    dot += left * right;
                    left_norm += left * left;
                    right_norm += right * right;
                }
                if left_norm == 0.0 || right_norm == 0.0 {
                    return Err("cosine distance is undefined for zero vectors".to_owned());
                }
                Ok(1.0 - dot / (left_norm.sqrt() * right_norm.sqrt()))
            }
            VectorMetric::DotProduct => Ok(-left
                .iter()
                .zip(right)
                .map(|(left, right)| f64::from(*left) * f64::from(*right))
                .sum::<f64>()),
            VectorMetric::Euclidean => Ok(left
                .iter()
                .zip(right)
                .map(|(left, right)| {
                    let delta = f64::from(*left) - f64::from(*right);
                    delta * delta
                })
                .sum::<f64>()
                .sqrt()),
        }
    }
}

struct CachedIndex {
    engine: Weak<PostingEngine>,
    generation: u64,
    index: Arc<HnswIndex>,
}

fn cache() -> &'static RwLock<HashMap<(usize, String), CachedIndex>> {
    static CACHE: OnceLock<RwLock<HashMap<(usize, String), CachedIndex>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(super) fn cached(
    engine: &Arc<PostingEngine>,
    attr: &str,
    generation: u64,
    options: HnswOptions,
) -> Option<Arc<HnswIndex>> {
    let key = (Arc::as_ptr(engine) as usize, attr.to_owned());
    let mut cache = cache().write().expect("HNSW cache lock poisoned");
    cache.retain(|_, entry| entry.engine.strong_count() > 0);
    let cached = cache.get(&key)?;
    if cached.generation != generation || !cached.index.matches(generation, options) {
        return None;
    }
    Some(cached.index.clone())
}

pub(super) fn cache_index(
    engine: &Arc<PostingEngine>,
    attr: &str,
    generation: u64,
    index: Arc<HnswIndex>,
) {
    let key = (Arc::as_ptr(engine) as usize, attr.to_owned());
    let mut cache = cache().write().expect("HNSW cache lock poisoned");
    cache.retain(|_, entry| entry.engine.strong_count() > 0);
    cache.insert(
        key.clone(),
        CachedIndex {
            engine: Arc::downgrade(engine),
            generation,
            index,
        },
    );
    while cache.len() > 8 {
        let Some(victim) = cache.keys().find(|candidate| **candidate != key).cloned() else {
            break;
        };
        cache.remove(&victim);
    }
}

fn sort_by_distance(nodes: &[Node], items: &mut [(usize, f64)]) {
    items.sort_by(|(left_idx, left_distance), (right_idx, right_distance)| {
        left_distance
            .total_cmp(right_distance)
            .then_with(|| nodes[*left_idx].uid.cmp(&nodes[*right_idx].uid))
    });
}

fn random_level(uid: u64, max_layers: usize) -> usize {
    let mut state = uid.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut level = 0;
    while level + 1 < max_layers {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^= value >> 31;
        if value % DEFAULT_M as u64 != 0 {
            break;
        }
        level += 1;
    }
    level
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_search_and_json_roundtrip() {
        let entries = (1_u8..=100)
            .map(|uid| (u64::from(uid), vec![f32::from(uid), 0.0]))
            .collect();
        let options = test_options();
        let index = HnswIndex::build(entries, 7, options).expect("build index");
        let encoded = serde_json::to_vec(&index).expect("serialize");
        let restored: HnswIndex = serde_json::from_slice(&encoded).expect("deserialize");
        restored.validate().expect("validate graph");
        assert!(restored.matches(7, options));
        let results = restored.search(&[49.5, 0.0], 3, 100).expect("search");
        assert_eq!(
            results.iter().map(|(uid, _)| *uid).collect::<Vec<_>>(),
            [49, 50, 48]
        );
    }

    #[test]
    fn rejects_out_of_range_neighbor_links() {
        let index = HnswIndex::build(
            vec![(1, vec![0.0, 1.0])],
            1,
            HnswOptions {
                dimension: 2,
                metric: VectorMetric::Euclidean,
                max_elements: 10,
                ef_construction: 32,
                max_layers: 4,
            },
        )
        .expect("build");
        let mut invalid = index;
        invalid.nodes[0].links[0].push(99);
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn random_levels_stay_below_layer_limit() {
        for uid in 0..10_000 {
            assert_eq!(random_level(uid, 1), 0);
            assert!(random_level(uid, 4) < 4);
        }
    }

    fn test_options() -> HnswOptions {
        HnswOptions {
            dimension: 2,
            metric: VectorMetric::Euclidean,
            max_elements: 1_000,
            ef_construction: 100,
            max_layers: 12,
        }
    }
}
