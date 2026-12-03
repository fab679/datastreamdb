//! Embedded graph engine: DQL, schema state, and (optionally) GraphQL.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
#[cfg(feature = "graphql")]
use std::{
    sync::Weak,
    time::{Duration, Instant},
};

use datastreamdb_posting::{
    IndexRebuild, PostingEngine,
    store::{PARTITION, read_chain},
};
use datastreamdb_query::{QueryEngine, request::uids_to_hex};
use datastreamdb_schema::{
    ParsedSchema, SchemaState, check_and_modify_pre_def_predicate, initial_schema, initial_types,
    is_pre_def_type_changed, parse_with_namespace,
};
use datastreamdb_store::{Backend, WriteBatch};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
#[cfg(feature = "query")]
use sha2::{Digest, Sha256};

#[cfg(feature = "graphql")]
use datastreamdb_graphql::{
    op::{BoundSchema, OpKind},
    resolve::GraphQlEngine,
    schemagen::new_handler,
    subscription::rewrite_subscription_keyword,
};

use crate::CoreError;

/// Meta partition for embedded engine state (separate from graph data).
pub(crate) const META_PARTITION: &str = "_datastreamdb_meta";
const META_VERSION: &[u8] = b"1";
const SCHEMA_HISTORY_KEY: &[u8] = b"schema-history";
const SCHEMA_GENERATION_KEY: &[u8] = b"schema-generation";
#[cfg(feature = "graphql")]
const GRAPHQL_SDL_KEY: &[u8] = b"graphql-sdl";
const TS_CEILING_KEY: &[u8] = b"ts-ceiling";
const POSTING_CACHE_ENTRIES: usize = 64;
const TIMESTAMP_RESERVE: u64 = 1_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SchemaRecord {
    kind: String,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    migration: Option<MigrationRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MigrationRecord {
    id: String,
    checksum: String,
}

#[cfg(feature = "graphql")]
struct GraphQlRuntime {
    sdl: String,
    engine: Arc<GraphQlEngine>,
    generation: u64,
}

/// Result of polling a GraphQL subscription.
#[cfg(feature = "graphql")]
#[derive(Debug, Clone)]
pub enum SubscriptionEvent {
    /// A changed GraphQL response.
    Changed(serde_json::Value),
    /// No change since the previous response.
    Unchanged,
    /// The subscription ended (schema replacement or explicit close).
    Closed,
}

#[cfg(feature = "graphql")]
struct SubscriptionInner {
    engine: Arc<GraphQlEngine>,
    query: String,
    variables: serde_json::Value,
    headers: HashMap<String, String>,
    poll_interval: Duration,
    generation: u64,
    initial: serde_json::Value,
    pending_initial: AtomicBool,
    last_json: Mutex<String>,
    closed: AtomicBool,
}

/// One poll-based GraphQL subscription handle.
#[cfg(feature = "graphql")]
pub struct Subscription {
    id: u64,
    inner: Arc<SubscriptionInner>,
    engine: Weak<GraphEngine>,
}

#[cfg(feature = "graphql")]
#[derive(Default)]
struct SubscriptionRegistry {
    next_id: AtomicU64,
    items: Mutex<HashMap<u64, Arc<SubscriptionInner>>>,
}

#[cfg(feature = "graphql")]
impl SubscriptionRegistry {
    fn clear(&self) {
        self.items.lock().clear();
    }
}

/// One embedded graph engine over a shared backend.
pub(crate) struct GraphEngine {
    store: Arc<dyn Backend>,
    posting: Arc<PostingEngine>,
    query: Arc<QueryEngine>,
    history: RwLock<Vec<SchemaRecord>>,
    schema_generation: AtomicU64,
    ts_ceiling: AtomicU64,
    schema_gate: RwLock<()>,
    dql_write_gate: Mutex<()>,
    schema_recovery_required: AtomicBool,
    #[cfg(feature = "graphql")]
    graphql: RwLock<Option<Arc<GraphQlRuntime>>>,
    #[cfg(feature = "graphql")]
    graphql_generation: AtomicU64,
    #[cfg(feature = "graphql")]
    subscriptions: SubscriptionRegistry,
}

impl std::fmt::Debug for GraphEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphEngine")
            .field("backend", &self.store.name())
            .field("ts_ceiling", &self.ts_ceiling.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl GraphEngine {
    pub(crate) fn open(store: Arc<dyn Backend>) -> Result<Arc<Self>, CoreError> {
        store
            .put(META_PARTITION, b"meta-version", META_VERSION)
            .map_err(CoreError::Store)?;

        let schema = Arc::new(SchemaState::new());
        for update in initial_schema(0, false) {
            schema.set(&update.predicate.clone(), update);
        }
        for update in initial_types(0, false) {
            schema.set_type(&update.type_name.clone(), update);
        }

        let posting = PostingEngine::open(store.clone(), schema, POSTING_CACHE_ENTRIES);
        let query = QueryEngine::open(posting.clone()).map_err(query_err)?;

        #[allow(unused_mut)]
        let mut history = load_history(&store)?;
        let stored_generation = load_generation(&store)?;
        let generation = hash_history(&history);
        let rebuild = stored_generation != Some(generation);
        for record in &history {
            match record.kind.as_str() {
                "desired" => {
                    let parsed = parse_with_namespace(&record.text, 0).map_err(schema_err)?;
                    apply_desired_schema(&posting, &parsed, rebuild)?;
                }
                "drop_predicate" => apply_drop_predicate(&posting, &record.text)?,
                "drop_type" => posting.schema().delete_type(&record.text),
                _ => apply_schema_text(&posting, &record.text, rebuild)?,
            }
        }
        if rebuild && !history.is_empty() {
            persist_history(&store, &history, generation)?;
        }

        // The oracle is in-memory; always take the higher of the persisted
        // reservation and the actual posting-chain maximum so a crash between
        // a mutation and its ceiling write cannot hide data on reopen.
        let ceiling = load_u64(&store, TS_CEILING_KEY)?
            .unwrap_or(0)
            .max(scan_max_ts(&store)?);
        posting.oracle().advance_to(ceiling);

        #[cfg(feature = "graphql")]
        let graphql = build_loaded_graphql(&store, &posting, &query, &mut history)?;
        #[cfg(feature = "graphql")]
        let generation = hash_history(&history);

        Ok(Arc::new(Self {
            store,
            posting,
            query,
            history: RwLock::new(history),
            schema_generation: AtomicU64::new(generation),
            ts_ceiling: AtomicU64::new(ceiling),
            schema_gate: RwLock::new(()),
            dql_write_gate: Mutex::new(()),
            schema_recovery_required: AtomicBool::new(false),
            #[cfg(feature = "graphql")]
            graphql: RwLock::new(graphql),
            #[cfg(feature = "graphql")]
            graphql_generation: AtomicU64::new(1),
            #[cfg(feature = "graphql")]
            subscriptions: SubscriptionRegistry::default(),
        }))
    }

    pub(crate) fn dql_query_json(&self, text: &str) -> Result<String, CoreError> {
        self.dql_query_json_with_variables(text, &serde_json::Value::Null)
    }

    pub(crate) fn dql_query_json_with_variables(
        &self,
        text: &str,
        variables: &serde_json::Value,
    ) -> Result<String, CoreError> {
        self.ensure_schema_ready()?;
        let _gate = self.schema_gate.read();
        let variables = dql_variable_strings(variables)?;
        let bytes = self
            .query
            .query_json_with_variables(0, text, self.posting.read_ts(), variables)
            .map_err(query_err)?;
        String::from_utf8(bytes).map_err(|err| CoreError::Query(err.to_string()))
    }

    pub(crate) fn dql_query(&self, text: &str) -> Result<serde_json::Value, CoreError> {
        let json = self.dql_query_json(text)?;
        serde_json::from_str(&json).map_err(|err| CoreError::Query(err.to_string()))
    }

    pub(crate) fn dql_mutate(&self, text: &str) -> Result<HashMap<String, u64>, CoreError> {
        self.ensure_schema_ready()?;
        let _write_gate = self.dql_write_gate.lock();
        let _gate = self.schema_gate.read();
        self.reserve_timestamp()?;
        self.query.mutate(0, text).map_err(query_err)
    }

    pub(crate) fn dql_upsert(
        &self,
        text: &str,
        variables: &serde_json::Value,
    ) -> Result<HashMap<String, u64>, CoreError> {
        self.ensure_schema_ready()?;
        let _write_gate = self.dql_write_gate.lock();
        let _gate = self.schema_gate.read();
        self.reserve_timestamp()?;
        let variables = dql_variable_strings(variables)?;
        self.query
            .upsert(0, self.posting.read_ts(), text, variables)
            .map_err(query_err)
    }

    pub(crate) fn dql_mutate_json(&self, text: &str) -> Result<String, CoreError> {
        let assigned = self.dql_mutate(text)?;
        serde_json::to_string(&uids_to_hex(&assigned))
            .map_err(|err| CoreError::Query(err.to_string()))
    }

    pub(crate) fn dql_alter(&self, text: &str) -> Result<(), CoreError> {
        self.ensure_schema_ready()?;
        let _gate = self.schema_gate.write();
        self.reserve_timestamp()?;
        let parsed = parse_with_namespace(text, 0).map_err(schema_err)?;
        apply_parsed_schema(&self.posting, &parsed, true)?;
        self.append_history("dql", text)
    }

    pub(crate) fn dql_migrate(
        &self,
        id: &str,
        schema_text: &str,
        confirm_changes: bool,
    ) -> Result<serde_json::Value, CoreError> {
        self.ensure_schema_ready()?;
        validate_migration_id(id)?;
        if schema_text.trim().is_empty() {
            return Err(CoreError::Schema(
                "migration schema must not be empty".to_owned(),
            ));
        }
        let checksum = migration_checksum(schema_text);
        let _gate = self.schema_gate.write();
        let migrations = self.migration_records();
        if let Some(existing) = migrations.iter().find(|migration| migration.id == id) {
            if existing.checksum != checksum {
                return Err(CoreError::Schema(format!(
                    "migration {id} was already applied with a different checksum"
                )));
            }
            return Ok(serde_json::json!({
                "id": id,
                "checksum": checksum,
                "applied": false,
            }));
        }
        if migrations
            .last()
            .is_some_and(|previous| previous.id.as_str() >= id)
        {
            return Err(CoreError::Schema(format!(
                "migration ID {id} must sort after the latest applied migration"
            )));
        }

        self.reserve_timestamp()?;
        let parsed = parse_with_namespace(schema_text, 0).map_err(schema_err)?;
        let current_schema = self.posting.schema();
        let plan = schema_plan_json(current_schema, &parsed);
        if plan.get("valid").and_then(serde_json::Value::as_bool) != Some(true) {
            return Err(CoreError::Schema(format!(
                "migration contains protected schema definitions: {}",
                plan["protected_definitions"]
            )));
        }
        if plan
            .get("requires_confirmation")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && !confirm_changes
        {
            return Err(CoreError::Schema(
                "migration changes existing schema; set confirm_changes=true after reviewing the schema plan"
                    .to_owned(),
            ));
        }
        apply_parsed_schema(&self.posting, &parsed, true)?;
        self.append_history_record(SchemaRecord {
            kind: "dql".to_owned(),
            text: schema_text.to_owned(),
            migration: Some(MigrationRecord {
                id: id.to_owned(),
                checksum: checksum.clone(),
            }),
        })?;
        Ok(serde_json::json!({
            "id": id,
            "checksum": checksum,
            "applied": true,
        }))
    }

    pub(crate) fn dql_migrations(&self) -> serde_json::Value {
        let _gate = self.schema_gate.read();
        serde_json::json!({
            "migrations": self.migration_records(),
        })
    }

    pub(crate) fn dql_schema(&self) -> serde_json::Value {
        let _gate = self.schema_gate.read();
        let schema = self.posting.schema();
        let mut predicates = schema
            .predicates()
            .into_iter()
            .filter_map(|name| {
                schema
                    .get(&name, false)
                    .map(|update| schema_update_json(&name, &update))
            })
            .collect::<Vec<_>>();
        predicates
            .sort_by(|left, right| left["predicate"].as_str().cmp(&right["predicate"].as_str()));

        let mut types = schema
            .types()
            .into_iter()
            .filter_map(|name| {
                schema.get_type(&name).map(|update| {
                    let (_, display_name) = datastreamdb_x::parse_namespace_attr(&name);
                    let fields = update
                        .fields
                        .iter()
                        .map(|field| schema_update_json(&field.predicate, field))
                        .collect::<Vec<_>>();
                    serde_json::json!({
                        "name": display_name,
                        "fields": fields,
                    })
                })
            })
            .collect::<Vec<_>>();
        types.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));

        let mut indexing = schema.indexing_predicates();
        indexing.sort();
        serde_json::json!({
            "generation": self.schema_generation.load(Ordering::Relaxed),
            "predicates": predicates,
            "types": types,
            "indexing_predicates": indexing,
        })
    }

    pub(crate) fn dql_schema_plan(&self, text: &str) -> Result<serde_json::Value, CoreError> {
        self.ensure_schema_ready()?;
        let parsed = parse_with_namespace(text, 0).map_err(schema_err)?;
        let _gate = self.schema_gate.read();
        let schema = self.posting.schema();
        Ok(schema_plan_json(schema, &parsed))
    }

    pub(crate) fn dql_schema_diff(&self, text: &str) -> Result<serde_json::Value, CoreError> {
        self.ensure_schema_ready()?;
        let parsed = parse_with_namespace(text, 0).map_err(schema_err)?;
        let _gate = self.schema_gate.read();
        Ok(schema_diff_json(self.posting.schema(), &parsed))
    }

    pub(crate) fn dql_schema_apply_desired(
        &self,
        text: &str,
        confirm_changes: bool,
    ) -> Result<serde_json::Value, CoreError> {
        self.ensure_schema_ready()?;
        let parsed = parse_with_namespace(text, 0).map_err(schema_err)?;
        let gate = self.schema_gate.write();
        let diff = schema_diff_json(self.posting.schema(), &parsed);
        if diff["valid"] != true {
            return Err(CoreError::Schema(format!(
                "desired schema is invalid: {}",
                diff["validation_errors"]
            )));
        }
        if diff["requires_confirmation"] == true && !confirm_changes {
            return Err(CoreError::Schema(
                "desired schema removes or changes existing definitions; review dql_schema_diff and retry with confirm_changes=true"
                    .to_owned(),
            ));
        }
        self.reserve_timestamp()?;
        let record = SchemaRecord {
            kind: "desired".to_owned(),
            text: text.to_owned(),
            migration: None,
        };
        self.append_history_record(record)?;
        self.schema_recovery_required.store(true, Ordering::Release);
        apply_desired_schema(&self.posting, &parsed, true)?;
        self.schema_recovery_required
            .store(false, Ordering::Release);
        drop(gate);
        Ok(serde_json::json!({
            "applied": true,
            "requires_confirmation": diff["requires_confirmation"],
            "schema": self.dql_schema(),
        }))
    }

    pub(crate) fn dql_drop_predicate(
        &self,
        predicate: &str,
        confirm: bool,
    ) -> Result<(), CoreError> {
        self.ensure_schema_ready()?;
        if !confirm {
            return Err(CoreError::Schema(
                "dropping a predicate deletes its data; set confirm=true after reviewing dql_schema_diff"
                    .to_owned(),
            ));
        }
        if predicate.is_empty() {
            return Err(CoreError::Schema(
                "predicate must be a non-empty DQL predicate".to_owned(),
            ));
        }
        let _gate = self.schema_gate.write();
        let attr = datastreamdb_x::namespace_attr(0, predicate);
        if datastreamdb_x::is_pre_defined_predicate(&attr) {
            return Err(CoreError::Schema(format!(
                "cannot drop protected predicate {predicate}"
            )));
        }
        let schema = self.posting.schema();
        let is_defined = schema.get(&attr, false).is_some();
        let has_postings = !self
            .store
            .scan_prefix(PARTITION, &datastreamdb_x::predicate_prefix(&attr))?
            .is_empty();
        if !is_defined && !has_postings {
            return Err(CoreError::Schema(format!(
                "predicate {predicate} is neither defined nor present in stored data"
            )));
        }
        self.reserve_timestamp()?;
        self.append_drop_predicate_history(&attr)?;
        self.schema_recovery_required.store(true, Ordering::Release);
        remove_predicate_schema(self.posting.schema(), &attr);
        self.schema_recovery_required
            .store(false, Ordering::Release);
        Ok(())
    }

    pub(crate) fn dql_drop_type(&self, type_name: &str, confirm: bool) -> Result<(), CoreError> {
        self.ensure_schema_ready()?;
        if !confirm {
            return Err(CoreError::Schema(
                "dropping a type changes type-based query results; set confirm=true after review"
                    .to_owned(),
            ));
        }
        if type_name.is_empty() {
            return Err(CoreError::Schema("type name must be non-empty".to_owned()));
        }
        let _gate = self.schema_gate.write();
        let name = datastreamdb_x::namespace_attr(0, type_name);
        if datastreamdb_x::is_pre_defined_type(&name) {
            return Err(CoreError::Schema(format!(
                "cannot drop protected type {type_name}"
            )));
        }
        if self.posting.schema().get_type(&name).is_none() {
            return Err(CoreError::Schema(format!(
                "type {type_name} is not defined"
            )));
        }
        self.reserve_timestamp()?;
        self.append_history_record(SchemaRecord {
            kind: "drop_type".to_owned(),
            text: name.clone(),
            migration: None,
        })?;
        self.schema_recovery_required.store(true, Ordering::Release);
        self.posting.schema().delete_type(&name);
        self.schema_recovery_required
            .store(false, Ordering::Release);
        Ok(())
    }

    fn ensure_schema_ready(&self) -> Result<(), CoreError> {
        if self.schema_recovery_required.load(Ordering::Acquire) {
            return Err(CoreError::Schema(
                "a persisted schema operation did not finish; close and reopen the database to recover it"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn append_drop_predicate_history(&self, attr: &str) -> Result<(), CoreError> {
        let mut batch = WriteBatch::new();
        let mut predicates = self.posting.schema().predicates_to_delete(attr);
        if predicates.is_empty() {
            predicates.push(attr.to_owned());
        }
        for predicate in &predicates {
            let prefix = datastreamdb_x::predicate_prefix(predicate);
            for (key, _) in self.store.scan_prefix(PARTITION, &prefix)? {
                batch.delete(PARTITION, &key);
            }
        }
        let mut history = self.history.write();
        history.push(SchemaRecord {
            kind: "drop_predicate".to_owned(),
            text: attr.to_owned(),
            migration: None,
        });
        let generation = hash_history(&history);
        let json =
            serde_json::to_vec(&*history).map_err(|err| CoreError::Schema(err.to_string()))?;
        batch.put(META_PARTITION, SCHEMA_HISTORY_KEY, &json);
        batch.put(
            META_PARTITION,
            SCHEMA_GENERATION_KEY,
            &generation.to_be_bytes(),
        );
        if let Err(err) = self.store.write_batch(&batch) {
            history.pop();
            return Err(CoreError::Store(err));
        }
        self.posting.memory().clear();
        self.schema_generation.store(generation, Ordering::Relaxed);
        Ok(())
    }

    #[cfg(feature = "graphql")]
    pub(crate) fn set_graphql_schema(&self, sdl: &str) -> Result<(), CoreError> {
        let _gate = self.schema_gate.write();
        self.reserve_timestamp()?;
        let handler = new_handler(sdl, false).map_err(gql_err)?;
        let dg_schema = handler.dg_schema().to_owned();
        let bound = BoundSchema::bind(&handler).map_err(gql_err)?;
        let engine = GraphQlEngine::new(bound, self.query.clone(), 0).map_err(gql_err)?;
        let parsed = parse_with_namespace(&dg_schema, 0).map_err(schema_err)?;
        apply_parsed_schema(&self.posting, &parsed, true)?;
        let generation = self.graphql_generation.fetch_add(1, Ordering::SeqCst) + 1;
        *self.graphql.write() = Some(Arc::new(GraphQlRuntime {
            sdl: sdl.to_owned(),
            engine: Arc::new(engine),
            generation,
        }));
        self.subscriptions.clear();
        self.append_history_with_sdl("graphql", &dg_schema, sdl)
    }

    #[cfg(feature = "graphql")]
    pub(crate) fn graphql_schema(&self) -> Option<String> {
        self.graphql
            .read()
            .as_ref()
            .map(|runtime| runtime.sdl.clone())
    }

    #[cfg(feature = "graphql")]
    pub(crate) fn graphql(
        &self,
        query: &str,
        operation: Option<&str>,
        variables: serde_json::Value,
        headers: &HashMap<String, String>,
    ) -> Result<serde_json::Value, CoreError> {
        let _gate = self.schema_gate.read();
        self.reserve_timestamp()?;
        let runtime = self.graphql_runtime()?;
        let response = futures::executor::block_on(
            runtime
                .engine
                .execute_named(query, operation, variables, headers),
        );
        response_value(&response)
    }

    #[cfg(feature = "graphql")]
    pub(crate) async fn graphql_async(
        &self,
        query: &str,
        operation: Option<&str>,
        variables: serde_json::Value,
        headers: &HashMap<String, String>,
    ) -> Result<serde_json::Value, CoreError> {
        self.reserve_timestamp()?;
        let runtime = {
            let _gate = self.schema_gate.read();
            self.graphql_runtime()?
        };
        let response = runtime
            .engine
            .execute_named(query, operation, variables, headers)
            .await;
        response_value(&response)
    }

    #[cfg(feature = "graphql")]
    pub(crate) fn graphql_subscribe(
        self: &Arc<Self>,
        query: &str,
        variables: serde_json::Value,
        headers: &HashMap<String, String>,
        poll_interval: Duration,
    ) -> Result<Subscription, CoreError> {
        let _gate = self.schema_gate.read();
        let runtime = self.graphql_runtime()?;
        let vars = json_vars(&variables);
        let operation = runtime
            .engine
            .shared()
            .bound
            .parse_operation(query, None, &vars)
            .map_err(gql_err)?;
        if operation.kind != OpKind::Subscription || operation.roots.len() != 1 {
            return Err(CoreError::GraphQl(
                "subscription must have exactly one root field".to_owned(),
            ));
        }
        let executable = rewrite_subscription_keyword(query);
        let response = futures::executor::block_on(runtime.engine.execute_named(
            &executable,
            None,
            variables.clone(),
            headers,
        ));
        if !response.errors.is_empty() {
            return Err(CoreError::GraphQl(
                response
                    .errors
                    .iter()
                    .map(|err| err.message.clone())
                    .collect::<Vec<_>>()
                    .join("; "),
            ));
        }
        let initial = response_value(&response)?;
        let last_json =
            serde_json::to_string(&response).map_err(|err| CoreError::GraphQl(err.to_string()))?;
        let id = self.subscriptions.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let inner = Arc::new(SubscriptionInner {
            engine: runtime.engine.clone(),
            query: executable,
            variables,
            headers: headers.clone(),
            poll_interval,
            generation: runtime.generation,
            initial: initial.clone(),
            pending_initial: AtomicBool::new(true),
            last_json: Mutex::new(last_json),
            closed: AtomicBool::new(false),
        });
        self.subscriptions.items.lock().insert(id, inner.clone());
        Ok(Subscription {
            id,
            inner,
            engine: Arc::downgrade(self),
        })
    }

    #[cfg(feature = "graphql")]
    pub(crate) fn graphql_next(
        self: &Arc<Self>,
        id: u64,
        wait: Duration,
    ) -> Result<SubscriptionEvent, CoreError> {
        let inner = self
            .subscriptions
            .items
            .lock()
            .get(&id)
            .cloned()
            .ok_or_else(|| CoreError::BadRequest(format!("unknown subscription {id}")))?;
        Subscription {
            id,
            inner,
            engine: Arc::downgrade(self),
        }
        .next_timeout(wait)
    }

    #[cfg(feature = "graphql")]
    pub(crate) fn graphql_unsubscribe(self: &Arc<Self>, id: u64) -> bool {
        let removed = self.subscriptions.items.lock().remove(&id);
        if let Some(inner) = removed {
            inner.closed.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    #[cfg(feature = "graphql")]
    fn graphql_runtime(&self) -> Result<Arc<GraphQlRuntime>, CoreError> {
        self.graphql
            .read()
            .clone()
            .ok_or_else(|| CoreError::GraphQl("GraphQL schema is not configured".to_owned()))
    }

    fn append_history(&self, kind: &str, text: &str) -> Result<(), CoreError> {
        self.append_history_record(SchemaRecord {
            kind: kind.to_owned(),
            text: text.to_owned(),
            migration: None,
        })
    }

    fn append_history_record(&self, record: SchemaRecord) -> Result<(), CoreError> {
        let mut history = self.history.write();
        history.push(record);
        let generation = hash_history(&history);
        if let Err(err) = persist_history(&self.store, &history, generation) {
            history.pop();
            return Err(err);
        }
        self.schema_generation.store(generation, Ordering::Relaxed);
        Ok(())
    }

    fn migration_records(&self) -> Vec<MigrationRecord> {
        self.history
            .read()
            .iter()
            .filter_map(|record| record.migration.clone())
            .collect()
    }

    #[cfg(feature = "graphql")]
    fn append_history_with_sdl(&self, kind: &str, text: &str, sdl: &str) -> Result<(), CoreError> {
        let mut history = self.history.write();
        history.push(SchemaRecord {
            kind: kind.to_owned(),
            text: text.to_owned(),
            migration: None,
        });
        let generation = hash_history(&history);
        let json =
            serde_json::to_vec(&*history).map_err(|err| CoreError::Schema(err.to_string()))?;
        let mut batch = WriteBatch::new();
        batch.put(META_PARTITION, SCHEMA_HISTORY_KEY, &json);
        batch.put(
            META_PARTITION,
            SCHEMA_GENERATION_KEY,
            &generation.to_be_bytes(),
        );
        batch.put(META_PARTITION, GRAPHQL_SDL_KEY, sdl.as_bytes());
        self.store.write_batch(&batch).map_err(CoreError::Store)?;
        self.schema_generation.store(generation, Ordering::Relaxed);
        Ok(())
    }

    fn reserve_timestamp(&self) -> Result<(), CoreError> {
        let current = self.posting.oracle().max_assigned();
        let ceiling = self.ts_ceiling.load(Ordering::Relaxed);
        if current.saturating_add(1) >= ceiling {
            let next = current.saturating_add(TIMESTAMP_RESERVE);
            self.store
                .put(META_PARTITION, TS_CEILING_KEY, &next.to_be_bytes())
                .map_err(CoreError::Store)?;
            self.posting.oracle().advance_to(next);
            self.ts_ceiling.store(next, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[cfg(feature = "graphql")]
impl Subscription {
    /// Subscription id used by the envelope/binding API.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Initial response captured at subscribe time.
    #[must_use]
    pub fn initial(&self) -> serde_json::Value {
        self.inner.initial.clone()
    }

    /// Polls immediately for a changed response.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] when re-execution fails.
    pub fn next(&self) -> Result<SubscriptionEvent, CoreError> {
        futures::executor::block_on(self.next_async())
    }

    /// Polls until a change, `timeout`, or closure.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] when re-execution fails.
    pub fn next_timeout(&self, timeout: Duration) -> Result<SubscriptionEvent, CoreError> {
        let deadline = Instant::now() + timeout;
        loop {
            let event = self.next()?;
            if !matches!(event, SubscriptionEvent::Unchanged) || Instant::now() >= deadline {
                return Ok(event);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let sleep = self.inner.poll_interval.min(remaining);
            if sleep.is_zero() {
                return Ok(SubscriptionEvent::Unchanged);
            }
            std::thread::sleep(sleep);
        }
    }

    /// Async poll for a changed response.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] when re-execution fails.
    pub async fn next_async(&self) -> Result<SubscriptionEvent, CoreError> {
        let Some(engine) = self.engine.upgrade() else {
            return Ok(SubscriptionEvent::Closed);
        };
        if self.inner.closed.load(Ordering::SeqCst)
            || self.inner.generation != engine.graphql_generation.load(Ordering::SeqCst)
        {
            return Ok(SubscriptionEvent::Closed);
        }
        if self.inner.pending_initial.swap(false, Ordering::SeqCst) {
            return Ok(SubscriptionEvent::Changed(self.inner.initial.clone()));
        }
        let response = self
            .inner
            .engine
            .execute_named(
                &self.inner.query,
                None,
                self.inner.variables.clone(),
                &self.inner.headers,
            )
            .await;
        let json =
            serde_json::to_string(&response).map_err(|err| CoreError::GraphQl(err.to_string()))?;
        let mut last = self.inner.last_json.lock();
        if json == *last {
            return Ok(SubscriptionEvent::Unchanged);
        }
        *last = json;
        Ok(SubscriptionEvent::Changed(response_value(&response)?))
    }

    /// Async stream of changes, polling with the configured interval.
    pub fn stream(
        self,
    ) -> impl futures::Stream<Item = Result<SubscriptionEvent, CoreError>> + Send + 'static {
        futures::stream::unfold(self, |sub| async move {
            loop {
                match sub.next_async().await {
                    Ok(SubscriptionEvent::Closed) => return None,
                    Ok(SubscriptionEvent::Unchanged) => {
                        tokio::time::sleep(sub.inner.poll_interval).await;
                    }
                    Ok(event) => return Some((Ok(event), sub)),
                    Err(err) => return Some((Err(err), sub)),
                }
            }
        })
    }

    /// Returns the id for the id-based envelope/binding API.
    ///
    /// The subscription remains registered until [`Subscription::close`] or
    /// [`crate::Instance::graphql_unsubscribe`] is called.
    #[must_use]
    pub fn into_id(self) -> u64 {
        self.id
    }

    /// Closes this subscription and unregisters it.
    pub fn close(&self) {
        if !self.inner.closed.swap(true, Ordering::SeqCst) {
            if let Some(engine) = self.engine.upgrade() {
                engine.subscriptions.items.lock().remove(&self.id);
            }
        }
    }
}

#[cfg(feature = "graphql")]
fn build_loaded_graphql(
    store: &Arc<dyn Backend>,
    posting: &Arc<PostingEngine>,
    query: &Arc<QueryEngine>,
    history: &mut Vec<SchemaRecord>,
) -> Result<Option<Arc<GraphQlRuntime>>, CoreError> {
    let Some(sdl) = load_string(store, GRAPHQL_SDL_KEY)? else {
        return Ok(None);
    };
    let handler = new_handler(&sdl, false).map_err(gql_err)?;
    let dg_schema = handler.dg_schema().to_owned();
    if !history.iter().any(|record| record.kind == "graphql") {
        apply_schema_text(posting, &dg_schema, true)?;
        history.push(SchemaRecord {
            kind: "graphql".to_owned(),
            text: dg_schema,
            migration: None,
        });
        let generation = hash_history(history);
        persist_history(store, history, generation)?;
    }
    let bound = BoundSchema::bind(&handler).map_err(gql_err)?;
    let engine = GraphQlEngine::new(bound, query.clone(), 0).map_err(gql_err)?;
    Ok(Some(Arc::new(GraphQlRuntime {
        sdl,
        engine: Arc::new(engine),
        generation: 1,
    })))
}

#[cfg(feature = "graphql")]
fn json_vars(value: &serde_json::Value) -> HashMap<String, serde_json::Value> {
    value
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(feature = "graphql")]
fn response_value<T: Serialize>(response: &T) -> Result<serde_json::Value, CoreError> {
    serde_json::to_value(response).map_err(|err| CoreError::GraphQl(err.to_string()))
}

fn apply_schema_text(
    posting: &Arc<PostingEngine>,
    text: &str,
    rebuild: bool,
) -> Result<(), CoreError> {
    let parsed = parse_with_namespace(text, 0).map_err(schema_err)?;
    apply_parsed_schema(posting, &parsed, rebuild)
}

fn apply_parsed_schema(
    posting: &Arc<PostingEngine>,
    parsed: &ParsedSchema,
    rebuild: bool,
) -> Result<(), CoreError> {
    let start_ts = posting.oracle().max_assigned();
    for update in &parsed.preds {
        let mut update = update.clone();
        if check_and_modify_pre_def_predicate(&mut update) {
            return Err(CoreError::Schema(format!(
                "cannot alter pre-defined predicate {}",
                update.predicate
            )));
        }
        let old = posting.schema().get(&update.predicate, false);
        posting
            .schema()
            .set(&update.predicate.clone(), update.clone());
        if rebuild && old.as_ref() != Some(&update) {
            IndexRebuild {
                attr: update.predicate.clone(),
                start_ts,
                old_schema: old,
                current_schema: update,
            }
            .rebuild(posting)
            .map_err(posting_err)?;
        }
    }
    for update in &parsed.types {
        if is_pre_def_type_changed(update) {
            return Err(CoreError::Schema(format!(
                "cannot alter pre-defined type {}",
                update.type_name
            )));
        }
        posting
            .schema()
            .set_type(&update.type_name.clone(), update.clone());
    }
    Ok(())
}

fn load_history(store: &Arc<dyn Backend>) -> Result<Vec<SchemaRecord>, CoreError> {
    let Some(bytes) = store
        .get(META_PARTITION, SCHEMA_HISTORY_KEY)
        .map_err(CoreError::Store)?
    else {
        return Ok(Vec::new());
    };
    serde_json::from_slice(&bytes).map_err(|err| CoreError::Schema(err.to_string()))
}

fn persist_history(
    store: &Arc<dyn Backend>,
    history: &[SchemaRecord],
    generation: u64,
) -> Result<(), CoreError> {
    let json = serde_json::to_vec(history).map_err(|err| CoreError::Schema(err.to_string()))?;
    let mut batch = WriteBatch::new();
    batch.put(META_PARTITION, SCHEMA_HISTORY_KEY, &json);
    batch.put(
        META_PARTITION,
        SCHEMA_GENERATION_KEY,
        &generation.to_be_bytes(),
    );
    store.write_batch(&batch).map_err(CoreError::Store)
}

fn load_generation(store: &Arc<dyn Backend>) -> Result<Option<u64>, CoreError> {
    load_u64(store, SCHEMA_GENERATION_KEY)
}

#[cfg(feature = "query")]
fn schema_diff_json(schema: &SchemaState, parsed: &ParsedSchema) -> serde_json::Value {
    let mut diff = schema_plan_json(schema, parsed);
    let desired_predicates = parsed
        .preds
        .iter()
        .map(|update| update.predicate.as_str())
        .collect::<std::collections::HashSet<_>>();
    let desired_types = parsed
        .types
        .iter()
        .map(|update| update.type_name.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut dropped_predicates = schema
        .predicates()
        .into_iter()
        .filter(|predicate| {
            datastreamdb_x::parse_namespace(predicate) == 0
                && !datastreamdb_x::is_pre_defined_predicate(predicate)
                && !desired_predicates.contains(predicate.as_str())
        })
        .collect::<Vec<_>>();
    dropped_predicates.sort();
    let mut dropped_types = schema
        .types()
        .into_iter()
        .filter(|type_name| {
            datastreamdb_x::parse_namespace(type_name) == 0
                && !datastreamdb_x::is_pre_defined_type(type_name)
                && !desired_types.contains(type_name.as_str())
        })
        .collect::<Vec<_>>();
    dropped_types.sort();

    let mut validation_errors = Vec::new();
    let desired_predicate_set = desired_predicates
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    for update in &parsed.types {
        for field in &update.fields {
            if !desired_predicate_set.contains(field.predicate.as_str())
                && !datastreamdb_x::is_pre_defined_predicate(&field.predicate)
            {
                validation_errors.push(format!(
                    "type {} references undeclared predicate {}",
                    datastreamdb_x::parse_attr(&update.type_name),
                    datastreamdb_x::parse_attr(&field.predicate)
                ));
            }
        }
    }

    let mut destructive_changes = Vec::new();
    destructive_changes.extend(dropped_predicates.iter().map(|predicate| {
        serde_json::json!({
            "kind": "predicate",
            "name": datastreamdb_x::parse_attr(predicate),
            "deletes_data": true,
        })
    }));
    destructive_changes.extend(dropped_types.iter().map(|type_name| {
        serde_json::json!({
            "kind": "type",
            "name": datastreamdb_x::parse_attr(type_name),
            "deletes_data": false,
        })
    }));
    let requires_confirmation =
        diff["requires_confirmation"] == true || !destructive_changes.is_empty();
    diff["valid"] = serde_json::Value::Bool(validation_errors.is_empty() && diff["valid"] == true);
    diff["requires_confirmation"] = serde_json::Value::Bool(requires_confirmation);
    diff["destructive_changes"] = serde_json::Value::Array(destructive_changes);
    diff["dropped_predicates"] = serde_json::json!(
        dropped_predicates
            .iter()
            .map(|predicate| datastreamdb_x::parse_attr(predicate))
            .collect::<Vec<_>>()
    );
    diff["dropped_types"] = serde_json::json!(
        dropped_types
            .iter()
            .map(|type_name| datastreamdb_x::parse_attr(type_name))
            .collect::<Vec<_>>()
    );
    diff["validation_errors"] = serde_json::json!(validation_errors);
    diff["mode"] = serde_json::json!("desired_state");
    diff
}

#[cfg(feature = "query")]
fn apply_desired_schema(
    posting: &Arc<PostingEngine>,
    parsed: &ParsedSchema,
    rebuild: bool,
) -> Result<(), CoreError> {
    apply_parsed_schema(posting, parsed, rebuild)?;
    let schema = posting.schema();
    let desired_predicates = parsed
        .preds
        .iter()
        .map(|update| update.predicate.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut predicates = schema
        .predicates()
        .into_iter()
        .filter(|predicate| {
            datastreamdb_x::parse_namespace(predicate) == 0
                && !datastreamdb_x::is_pre_defined_predicate(predicate)
                && !desired_predicates.contains(predicate.as_str())
        })
        .collect::<Vec<_>>();
    predicates.sort();
    for predicate in predicates {
        apply_drop_predicate(posting, &predicate)?;
    }

    let desired_types = parsed
        .types
        .iter()
        .map(|update| update.type_name.as_str())
        .collect::<std::collections::HashSet<_>>();
    for type_name in schema.types() {
        if datastreamdb_x::parse_namespace(&type_name) == 0
            && !datastreamdb_x::is_pre_defined_type(&type_name)
            && !desired_types.contains(type_name.as_str())
        {
            schema.delete_type(&type_name);
        }
    }
    Ok(())
}

#[cfg(feature = "query")]
fn apply_drop_predicate(posting: &Arc<PostingEngine>, attr: &str) -> Result<(), CoreError> {
    posting
        .delete_predicate(attr)
        .map_err(|err| CoreError::Posting(err.to_string()))?;
    remove_predicate_schema(posting.schema(), attr);
    Ok(())
}

#[cfg(feature = "query")]
fn remove_predicate_schema(schema: &SchemaState, attr: &str) {
    for predicate in schema.predicates_to_delete(attr) {
        schema.delete(&predicate);
    }
    for type_name in schema.types() {
        if let Some(mut update) = schema.get_type(&type_name) {
            let original_len = update.fields.len();
            update.fields.retain(|field| field.predicate != attr);
            if update.fields.len() != original_len {
                schema.set_type(&type_name, update);
            }
        }
    }
}

#[cfg(feature = "query")]
fn schema_plan_json(schema: &SchemaState, parsed: &ParsedSchema) -> serde_json::Value {
    let mut protected = Vec::new();
    let predicates = parsed
        .preds
        .iter()
        .map(|update| {
            let mut candidate = update.clone();
            let is_protected =
                datastreamdb_schema::check_and_modify_pre_def_predicate(&mut candidate);
            let action = if is_protected {
                protected.push(update.predicate.clone());
                "protected"
            } else {
                match schema.get(&update.predicate, false) {
                    None => "add",
                    Some(current) if current == *update => "unchanged",
                    Some(_) => "change",
                }
            };
            serde_json::json!({
                "predicate": update.predicate,
                "action": action,
                "definition": schema_update_json(&update.predicate, update),
            })
        })
        .collect::<Vec<_>>();
    let types = parsed
        .types
        .iter()
        .map(|update| {
            let is_protected = datastreamdb_schema::is_pre_def_type_changed(update);
            let action = if is_protected {
                protected.push(update.type_name.clone());
                "protected"
            } else {
                match schema.get_type(&update.type_name) {
                    None => "add",
                    Some(current) if current == *update => "unchanged",
                    Some(_) => "change",
                }
            };
            let (_, name) = datastreamdb_x::parse_namespace_attr(&update.type_name);
            serde_json::json!({
                "name": name,
                "action": action,
                "fields": update.fields.iter()
                    .map(|field| schema_update_json(&field.predicate, field))
                    .collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let requires_confirmation = predicates
        .iter()
        .chain(types.iter())
        .any(|entry| entry["action"] == "change" || entry["action"] == "protected");
    serde_json::json!({
        "valid": protected.is_empty(),
        "validation_scope": "syntax_and_protected_schema_only",
        "requires_confirmation": requires_confirmation,
        "protected_definitions": protected,
        "destructive_changes": [],
        "predicates": predicates,
        "types": types,
    })
}

#[cfg(feature = "query")]
fn schema_update_json(
    predicate: &str,
    update: &datastreamdb_schema::SchemaUpdate,
) -> serde_json::Value {
    let (_, display_name) = datastreamdb_x::parse_namespace_attr(predicate);
    let value_type = datastreamdb_types::TypeId::try_from(update.value_type)
        .map_or("unknown", datastreamdb_types::TypeId::as_str);
    let directive = match update.directive_enum() {
        Some(datastreamdb_schema::Directive::None) => "none",
        Some(datastreamdb_schema::Directive::Index) => "index",
        Some(datastreamdb_schema::Directive::Reverse) => "reverse",
        Some(datastreamdb_schema::Directive::Delete) => "delete",
        None => "unknown",
    };
    serde_json::json!({
        "predicate": display_name,
        "type": value_type,
        "directive": directive,
        "tokenizers": update.tokenizer,
        "index_specs": update.index_specs.iter().map(|spec| {
            serde_json::json!({
                "name": spec.name,
                "options": spec.options.iter().map(|option| {
                    serde_json::json!({"key": option.key, "value": option.value})
                }).collect::<Vec<_>>(),
            })
        }).collect::<Vec<_>>(),
        "count": update.count,
        "list": update.list,
        "upsert": update.upsert,
        "lang": update.lang,
        "unique": update.unique,
        "non_nullable": update.non_nullable,
        "non_nullable_list": update.non_nullable_list,
        "object_type": update.object_type_name,
    })
}

#[cfg(feature = "query")]
fn dql_variable_strings(value: &serde_json::Value) -> Result<HashMap<String, String>, CoreError> {
    let Some(object) = value.as_object() else {
        if value.is_null() {
            return Ok(HashMap::new());
        }
        return Err(CoreError::BadRequest(
            "DQL variables must be a JSON object".to_owned(),
        ));
    };

    let mut variables = HashMap::with_capacity(object.len());
    for (name, value) in object {
        let name = name.strip_prefix('$').unwrap_or(name);
        if name.is_empty() {
            return Err(CoreError::BadRequest(
                "DQL variable names cannot be empty".to_owned(),
            ));
        }
        let text = match value {
            serde_json::Value::String(value) => value.clone(),
            serde_json::Value::Number(value) => value.to_string(),
            serde_json::Value::Bool(value) => value.to_string(),
            serde_json::Value::Null => String::new(),
            serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
                return Err(CoreError::BadRequest(format!(
                    "DQL variable {name:?} must be a scalar JSON value"
                )));
            }
        };
        let key = format!("${name}");
        if variables.insert(key.clone(), text).is_some() {
            return Err(CoreError::BadRequest(format!(
                "DQL variable {key} was provided more than once"
            )));
        }
    }
    Ok(variables)
}

#[cfg(feature = "graphql")]
fn load_string(store: &Arc<dyn Backend>, key: &[u8]) -> Result<Option<String>, CoreError> {
    let Some(bytes) = store.get(META_PARTITION, key).map_err(CoreError::Store)? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|err| CoreError::BadRequest(err.to_string()))
}

fn load_u64(store: &Arc<dyn Backend>, key: &[u8]) -> Result<Option<u64>, CoreError> {
    let Some(bytes) = store.get(META_PARTITION, key).map_err(CoreError::Store)? else {
        return Ok(None);
    };
    let array: [u8; 8] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| CoreError::BadRequest(format!("invalid meta value for {key:?}")))?;
    Ok(Some(u64::from_be_bytes(array)))
}

fn scan_max_ts(store: &Arc<dyn Backend>) -> Result<u64, CoreError> {
    let pairs = store
        .scan_prefix(PARTITION, b"")
        .map_err(CoreError::Store)?;
    let mut max_ts = 0;
    for (key, _) in pairs {
        if let Some(chain) = read_chain(store.as_ref(), &key).map_err(posting_err)? {
            max_ts = max_ts.max(chain.max_ts());
        }
    }
    Ok(max_ts)
}

fn hash_history(history: &[SchemaRecord]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for record in history {
        for byte in record.kind.as_bytes().iter().chain(record.text.as_bytes()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        if let Some(migration) = &record.migration {
            for byte in migration
                .id
                .bytes()
                .chain([0])
                .chain(migration.checksum.bytes())
            {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    hash
}

#[cfg(feature = "query")]
fn validate_migration_id(id: &str) -> Result<(), CoreError> {
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(CoreError::Schema(
            "migration ID must contain only ASCII letters, digits, '.', '_' or '-'".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(feature = "query")]
fn migration_checksum(schema_text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(schema_text.as_bytes());
    let mut checksum = String::with_capacity(digest.len() * 2);
    for byte in digest {
        checksum.push(char::from(HEX[usize::from(byte >> 4)]));
        checksum.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    checksum
}

#[allow(clippy::needless_pass_by_value, reason = "map_err adapter")]
fn query_err(err: datastreamdb_query::QueryError) -> CoreError {
    CoreError::Query(err.to_string())
}

#[allow(clippy::needless_pass_by_value, reason = "map_err adapter")]
fn schema_err(err: datastreamdb_schema::SchemaError) -> CoreError {
    CoreError::Schema(err.to_string())
}

#[allow(clippy::needless_pass_by_value, reason = "map_err adapter")]
fn posting_err(err: datastreamdb_posting::PostingError) -> CoreError {
    CoreError::Posting(err.to_string())
}

#[cfg(feature = "graphql")]
fn gql_err(err: impl std::fmt::Display) -> CoreError {
    CoreError::GraphQl(err.to_string())
}
