//! Embeddable multi-instance engine facade: open, query, mutate, close.
//!
//! [`Instance`] is the unit of embedding: a host opens any number of isolated
//! instances per process and drives each through typed helpers
//! ([`Instance::put`], [`Instance::get`], [`Instance::scan`], …) or the JSON
//! envelope ([`Instance::execute`]). All bindings (TypeScript, Python, C ABI)
//! funnel through this API. Dropping the last handle flushes and closes that
//! instance. Query planning/execution lands per `TODO.md`; M1 runs document
//! KV ops over [`datastreamdb_store::Backend`].

#![warn(missing_docs)]

#[cfg(feature = "query")]
use std::collections::HashMap;
#[cfg(feature = "graphql")]
use std::time::Duration;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[cfg(feature = "query")]
use datastreamdb_query::request::uids_to_hex;
#[cfg(feature = "fjall")]
use datastreamdb_store::FjallBackend;
use datastreamdb_store::{Backend, MemoryBackend};
use serde::{Deserialize, Serialize};

#[cfg(feature = "query")]
mod graph;
#[cfg(feature = "query")]
use graph::GraphEngine;
#[cfg(feature = "graphql")]
pub use graph::{Subscription, SubscriptionEvent};

pub use datastreamdb_store::{KvPair, WriteBatch, WriteOp};

/// Meta partition for embedded engine state (DQL/GraphQL schema history).
#[cfg(feature = "query")]
pub const META_PARTITION: &str = graph::META_PARTITION;

/// Default GraphQL subscription poll interval.
#[cfg(feature = "graphql")]
pub const DEFAULT_GRAPHQL_POLL: Duration = Duration::from_millis(100);
#[cfg(feature = "graphql")]
const DEFAULT_GRAPHQL_POLL_MS: u64 = 100;

/// Maximum blocking wait for a GraphQL subscription poll.
#[cfg(feature = "graphql")]
pub const MAX_GRAPHQL_WAIT: Duration = Duration::from_secs(30);

/// Default partition for instance key operations.
pub const DEFAULT_PARTITION: &str = "default";

/// Default cap for envelope scans when `limit` is omitted.
pub const DEFAULT_SCAN_LIMIT: usize = 1000;

/// Hard cap for envelope scans (hosts asking for more are clamped).
pub const MAX_SCAN_LIMIT: usize = 100_000;

/// Engine errors. Messages are host-safe (no key/value bytes, no paths).
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// Malformed config or request payload.
    #[error("bad request: {0}")]
    BadRequest(String),
    /// Storage failure.
    #[error("storage failure: {0}")]
    Store(#[from] datastreamdb_store::StoreError),
    /// DQL parse/execution failure.
    #[cfg(feature = "query")]
    #[error("query failed: {0}")]
    Query(String),
    /// Schema parse/apply failure.
    #[cfg(feature = "query")]
    #[error("schema failed: {0}")]
    Schema(String),
    /// Posting/index rebuild failure.
    #[cfg(feature = "query")]
    #[error("posting failed: {0}")]
    Posting(String),
    /// GraphQL schema/execution failure.
    #[cfg(feature = "graphql")]
    #[error("graphql failed: {0}")]
    GraphQl(String),
}

impl CoreError {
    /// Stable machine-readable error code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "bad_request",
            Self::Store(_) => "storage_error",
            #[cfg(feature = "query")]
            Self::Query(_) => "query_error",
            #[cfg(feature = "query")]
            Self::Schema(_) => "schema_error",
            #[cfg(feature = "query")]
            Self::Posting(_) => "posting_error",
            #[cfg(feature = "graphql")]
            Self::GraphQl(_) => "graphql_error",
        }
    }
}

/// Configuration for one [`Instance`]. Unknown fields are rejected.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceConfig {
    /// Database directory, or `None` for a pure in-memory instance.
    /// The directory is locked while the instance is open.
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
    /// Tenant label used in logs, metrics, and responses.
    #[serde(default = "default_tenant")]
    pub tenant: String,
}

fn default_tenant() -> String {
    "default".to_owned()
}

impl InstanceConfig {
    /// In-memory instance with the default tenant.
    #[must_use]
    pub fn memory() -> Self {
        Self {
            data_dir: None,
            tenant: default_tenant(),
        }
    }

    /// Parses JSON config, e.g. `{"data_dir": "/tmp/g", "tenant": "a"}`.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::BadRequest`] on malformed JSON or unknown fields.
    pub fn from_json(json: &str) -> Result<Self, CoreError> {
        serde_json::from_str(json).map_err(|err| CoreError::BadRequest(err.to_string()))
    }
}

/// One isolated database instance. Cheap to clone (`Arc` inside bindings).
#[derive(Debug)]
pub struct Instance {
    id: uuid::Uuid,
    tenant: String,
    store: Arc<dyn Backend>,
    executed: AtomicU64,
    #[cfg(feature = "query")]
    graph: Option<Arc<GraphEngine>>,
}

impl Instance {
    /// Opens an instance: memory backend, or locked fjall directory when
    /// `data_dir` is set.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] when the directory cannot be opened or is locked.
    pub fn open(config: InstanceConfig) -> Result<Arc<Self>, CoreError> {
        let store: Arc<dyn Backend> = match config.data_dir {
            None => Arc::new(MemoryBackend::new()),
            Some(dir) => {
                #[cfg(feature = "fjall")]
                {
                    Arc::new(FjallBackend::open(&dir)?)
                }
                #[cfg(not(feature = "fjall"))]
                {
                    let _ = dir;
                    return Err(datastreamdb_store::StoreError::BackendUnavailable.into());
                }
            }
        };
        #[cfg(feature = "query")]
        let graph = Some(GraphEngine::open(store.clone())?);
        let instance = Arc::new(Self {
            id: uuid::Uuid::new_v4(),
            tenant: config.tenant,
            store,
            executed: AtomicU64::new(0),
            #[cfg(feature = "query")]
            graph,
        });
        tracing::debug!(instance = %instance.id, backend = instance.store.name(), "opened");
        Ok(instance)
    }

    /// Unique id assigned at open.
    #[must_use]
    pub fn id(&self) -> uuid::Uuid {
        self.id
    }

    /// Tenant label from config.
    #[must_use]
    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    /// Storage backend name (`"memory"` or `"fjall"`).
    #[must_use]
    pub fn backend_name(&self) -> &'static str {
        self.store.name()
    }

    /// Number of [`Instance::execute`] calls served.
    #[must_use]
    pub fn executed(&self) -> u64 {
        self.executed.load(Ordering::Relaxed)
    }

    /// Raw key write into [`DEFAULT_PARTITION`].
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn put(&self, key: &str, value: &[u8]) -> Result<(), CoreError> {
        self.store.put(DEFAULT_PARTITION, key.as_bytes(), value)?;
        Ok(())
    }

    /// Raw key read from [`DEFAULT_PARTITION`].
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CoreError> {
        Ok(self.store.get(DEFAULT_PARTITION, key.as_bytes())?)
    }

    /// Raw key delete from [`DEFAULT_PARTITION`] (missing keys are a no-op).
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn delete(&self, key: &str) -> Result<(), CoreError> {
        self.store.delete(DEFAULT_PARTITION, key.as_bytes())?;
        Ok(())
    }

    /// Prefix scan over [`DEFAULT_PARTITION`] in key order, capped at `limit`
    /// pairs. Keys are lossy UTF-8 (raw bytes stay available via `get`).
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn scan(&self, prefix: &str, limit: usize) -> Result<Vec<(String, Vec<u8>)>, CoreError> {
        let pairs = self
            .store
            .scan_prefix(DEFAULT_PARTITION, prefix.as_bytes())?;
        Ok(pairs
            .into_iter()
            .take(limit.min(MAX_SCAN_LIMIT))
            .map(|(k, v)| (String::from_utf8_lossy(&k).into_owned(), v))
            .collect())
    }

    /// Applies an atomic [`WriteBatch`] (any partition).
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn write_batch(&self, batch: &WriteBatch) -> Result<(), CoreError> {
        self.store.write_batch(batch)?;
        Ok(())
    }

    /// Deletes keys over `start..end` in [`DEFAULT_PARTITION`].
    /// Returns the delete count.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn delete_range(&self, start: &str, end: &str) -> Result<u64, CoreError> {
        Ok(self
            .store
            .delete_range(DEFAULT_PARTITION, start.as_bytes(), end.as_bytes())?)
    }

    /// Makes all prior writes durable.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on storage failure.
    pub fn flush(&self) -> Result<(), CoreError> {
        self.store.flush()?;
        Ok(())
    }

    #[cfg(feature = "query")]
    fn graph(&self) -> Result<&Arc<GraphEngine>, CoreError> {
        self.graph
            .as_ref()
            .ok_or_else(|| CoreError::BadRequest("graph support is not enabled".to_owned()))
    }

    /// Executes a DQL query and returns the parsed JSON result.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Query`] on parse/execution failure.
    #[cfg(feature = "query")]
    pub fn dql_query(&self, text: &str) -> Result<serde_json::Value, CoreError> {
        self.graph()?.dql_query(text)
    }

    /// Executes a DQL query and returns the raw JSON string.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Query`] on parse/execution failure.
    #[cfg(feature = "query")]
    pub fn dql_query_json(&self, text: &str) -> Result<String, CoreError> {
        self.graph()?.dql_query_json(text)
    }

    /// Executes a DQL query with JSON scalar variables and returns JSON.
    ///
    /// Variable object keys may be written as `name` or `$name`; the DQL
    /// declaration supplies each variable's type. String values are passed as
    /// scalar values and are never interpolated into the query text.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::BadRequest`] for invalid variable values and
    /// [`CoreError::Query`] on parse/execution failure.
    #[cfg(feature = "query")]
    pub fn dql_query_with_variables(
        &self,
        text: &str,
        variables: &serde_json::Value,
    ) -> Result<serde_json::Value, CoreError> {
        let json = self
            .graph()?
            .dql_query_json_with_variables(text, variables)?;
        serde_json::from_str(&json).map_err(|err| CoreError::Query(err.to_string()))
    }

    /// Executes a DQL query with JSON scalar variables and returns raw JSON.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on invalid variables, parse, or execution failure.
    #[cfg(feature = "query")]
    pub fn dql_query_json_with_variables(
        &self,
        text: &str,
        variables: &serde_json::Value,
    ) -> Result<String, CoreError> {
        self.graph()?.dql_query_json_with_variables(text, variables)
    }

    /// Applies a DQL set/delete mutation, returning assigned blank-node UIDs.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Query`] on parse/execution failure.
    #[cfg(feature = "query")]
    pub fn dql_mutate(&self, text: &str) -> Result<HashMap<String, u64>, CoreError> {
        self.graph()?.dql_mutate(text)
    }

    /// Applies a DQL mutation and returns `{blank: uid}` JSON.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Query`] on parse/execution failure.
    #[cfg(feature = "query")]
    pub fn dql_mutate_json(&self, text: &str) -> Result<String, CoreError> {
        self.graph()?.dql_mutate_json(text)
    }

    /// Executes a DQL upsert with scalar JSON variables.
    ///
    /// Query and DQL writes through the same instance are serialized during
    /// execution. UID-variable references in mutation blocks are expanded;
    /// value-variable references are not supported.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Query`] on parse, condition, query, or mutation
    /// failure, and [`CoreError::BadRequest`] for non-scalar variables.
    #[cfg(feature = "query")]
    pub fn dql_upsert(
        &self,
        text: &str,
        variables: &serde_json::Value,
    ) -> Result<HashMap<String, u64>, CoreError> {
        self.graph()?.dql_upsert(text, variables)
    }

    /// Executes a DQL upsert and returns assigned blank-node UIDs as JSON.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on parse, query, or mutation failure.
    #[cfg(feature = "query")]
    pub fn dql_upsert_json(
        &self,
        text: &str,
        variables: &serde_json::Value,
    ) -> Result<String, CoreError> {
        let assigned = self.dql_upsert(text, variables)?;
        serde_json::to_string(&uids_to_hex(&assigned))
            .map_err(|err| CoreError::Query(err.to_string()))
    }

    /// Applies additive/updating DQL schema text.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] or [`CoreError::Posting`] on failure.
    #[cfg(feature = "query")]
    pub fn dql_alter(&self, schema_text: &str) -> Result<(), CoreError> {
        self.graph()?.dql_alter(schema_text)
    }

    /// Returns the active predicates, types, indexes, and index-build state.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::BadRequest`] if graph support is disabled.
    #[cfg(feature = "query")]
    pub fn dql_schema(&self) -> Result<serde_json::Value, CoreError> {
        Ok(self.graph()?.dql_schema())
    }

    /// Parses DQL schema text and previews its additions and changes.
    ///
    /// A schema plan never applies changes. Validation covers syntax and
    /// protected built-in definitions, not index rebuild feasibility or
    /// data-dependent failures. `requires_confirmation` is advisory;
    /// [`Self::dql_alter`] does not enforce it.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] for invalid schema text.
    #[cfg(feature = "query")]
    pub fn dql_schema_plan(&self, schema_text: &str) -> Result<serde_json::Value, CoreError> {
        self.graph()?.dql_schema_plan(schema_text)
    }

    /// Compares a complete desired DQL schema with the active schema.
    ///
    /// Omissions are reported as destructive drops, but diffing never changes
    /// the database. A new database remains schemaless until the caller opts in
    /// to `dql_alter` or desired-state application.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] for invalid schema text.
    #[cfg(feature = "query")]
    pub fn dql_schema_diff(&self, schema_text: &str) -> Result<serde_json::Value, CoreError> {
        self.graph()?.dql_schema_diff(schema_text)
    }

    /// Applies a complete desired DQL schema, including confirmed drops.
    ///
    /// This is opt-in and destructive: omitted predicates lose their data.
    /// Use [`Self::dql_schema_diff`] first; changes to existing definitions or
    /// omitted definitions require `confirm_changes=true`. `dql_alter` remains
    /// patch-style and never drops omitted definitions.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] for invalid schema or missing confirmation,
    /// and [`CoreError::Posting`] when schema rebuild or drop fails.
    #[cfg(feature = "query")]
    pub fn dql_schema_apply_desired(
        &self,
        schema_text: &str,
        confirm_changes: bool,
    ) -> Result<serde_json::Value, CoreError> {
        self.graph()?
            .dql_schema_apply_desired(schema_text, confirm_changes)
    }

    /// Drops one predicate and all its data, requiring explicit confirmation.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] for unknown/protected predicates or
    /// missing confirmation, and [`CoreError::Store`] on persistence failure.
    #[cfg(feature = "query")]
    pub fn dql_drop_predicate(&self, predicate: &str, confirm: bool) -> Result<(), CoreError> {
        self.graph()?.dql_drop_predicate(predicate, confirm)
    }

    /// Drops one named DQL type definition, preserving `datastreamdb.type`
    /// membership edges.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] for unknown/protected types or missing
    /// confirmation.
    #[cfg(feature = "query")]
    pub fn dql_drop_type(&self, type_name: &str, confirm: bool) -> Result<(), CoreError> {
        self.graph()?.dql_drop_type(type_name, confirm)
    }

    /// Applies one ordered, checksummed DQL schema migration.
    ///
    /// Repeating an applied migration with identical text is a no-op; reusing
    /// its ID with different text or applying IDs out of order is rejected.
    /// Changes to existing definitions require `confirm_changes`. This records
    /// migration history but does not provide rollback or transactional index
    /// rebuilds.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Schema`] when the ID, checksum, ordering,
    /// confirmation, or DQL schema is invalid.
    #[cfg(feature = "query")]
    pub fn dql_migrate(
        &self,
        id: &str,
        schema_text: &str,
        confirm_changes: bool,
    ) -> Result<serde_json::Value, CoreError> {
        self.graph()?.dql_migrate(id, schema_text, confirm_changes)
    }

    /// Lists applied DQL migrations in application order.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::BadRequest`] if graph support is disabled.
    #[cfg(feature = "query")]
    pub fn dql_migrations(&self) -> Result<serde_json::Value, CoreError> {
        Ok(self.graph()?.dql_migrations())
    }

    /// Returns an `{"ok":...}` JSON envelope for an operation request.
    ///
    /// Unlike [`Instance::execute`], operation failures are encoded as
    /// `{"ok":false,"error":{"code":...,"message":...}}`, making this
    /// suitable for clients that need stable machine-readable errors.
    ///
    /// # Errors
    ///
    /// Returns a JSON serialization error if the response cannot be encoded.
    pub fn execute_result_json(
        self: &Arc<Self>,
        request: &str,
    ) -> Result<String, serde_json::Error> {
        let envelope = match self.execute(request) {
            Ok(response) => serde_json::json!({
                "ok": true,
                "result": serde_json::from_str::<serde_json::Value>(&response)?,
            }),
            Err(error) => serde_json::json!({
                "ok": false,
                "error": {
                    "code": error.code(),
                    "message": error.to_string(),
                },
            }),
        };
        serde_json::to_string(&envelope)
    }

    /// Installs/replaces the embedded GraphQL schema from original user SDL.
    ///
    /// GraphQL is legacy and planned for removal in 0.4. Use DQL schema APIs.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] or [`CoreError::Schema`] on failure.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL schema APIs. Removal is planned for 0.4.")]
    pub fn set_graphql_schema(&self, sdl: &str) -> Result<(), CoreError> {
        self.graph()?.set_graphql_schema(sdl)
    }

    /// Original GraphQL SDL currently installed, if any.
    ///
    /// GraphQL is legacy and planned for removal in 0.4.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL schema APIs. Removal is planned for 0.4.")]
    #[must_use]
    pub fn graphql_schema(&self) -> Option<String> {
        self.graph.as_ref().and_then(|graph| graph.graphql_schema())
    }

    /// Executes a GraphQL query or mutation synchronously.
    ///
    /// GraphQL is legacy and planned for removal in 0.4. Use DQL APIs.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] on schema/execution failure.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL APIs. Removal is planned for 0.4.")]
    pub fn graphql(
        &self,
        query: &str,
        operation: Option<&str>,
        variables: serde_json::Value,
        headers: &HashMap<String, String>,
    ) -> Result<serde_json::Value, CoreError> {
        self.graph()?.graphql(query, operation, variables, headers)
    }

    /// Async GraphQL query/mutation execution.
    ///
    /// GraphQL is legacy and planned for removal in 0.4. Use DQL APIs.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] on schema/execution failure.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL APIs. Removal is planned for 0.4.")]
    pub async fn graphql_async(
        &self,
        query: &str,
        operation: Option<&str>,
        variables: serde_json::Value,
        headers: &HashMap<String, String>,
    ) -> Result<serde_json::Value, CoreError> {
        self.graph()?
            .graphql_async(query, operation, variables, headers)
            .await
    }

    /// Creates a poll-based GraphQL subscription.
    ///
    /// GraphQL is legacy and planned for removal in 0.4.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::GraphQl`] when no schema is installed or the
    /// operation is invalid.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL APIs. Removal is planned for 0.4.")]
    pub fn graphql_subscribe(
        self: &Arc<Self>,
        query: &str,
        variables: serde_json::Value,
        headers: &HashMap<String, String>,
        poll_interval: Duration,
    ) -> Result<Subscription, CoreError> {
        self.graph()?
            .graphql_subscribe(query, variables, headers, poll_interval)
    }

    /// Polls a subscription by id, waiting up to `wait`.
    ///
    /// GraphQL is legacy and planned for removal in 0.4.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] when the id is unknown or execution fails.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL APIs. Removal is planned for 0.4.")]
    pub fn graphql_next(
        self: &Arc<Self>,
        id: u64,
        wait: Duration,
    ) -> Result<SubscriptionEvent, CoreError> {
        self.graph()?.graphql_next(id, wait)
    }

    /// Polls a subscription and returns `{changed,closed,response?}` JSON.
    ///
    /// GraphQL is legacy and planned for removal in 0.4.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] when the id is unknown or execution fails.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL APIs. Removal is planned for 0.4.")]
    pub fn graphql_next_json(
        self: &Arc<Self>,
        id: u64,
        wait: Duration,
    ) -> Result<String, CoreError> {
        #[allow(deprecated)]
        let event = self.graphql_next(id, wait)?;
        let value = match event {
            SubscriptionEvent::Changed(response) => serde_json::json!({
                "changed": true, "closed": false, "response": response
            }),
            SubscriptionEvent::Unchanged => serde_json::json!({
                "changed": false, "closed": false
            }),
            SubscriptionEvent::Closed => serde_json::json!({
                "changed": false, "closed": true
            }),
        };
        serde_json::to_string(&value).map_err(|err| CoreError::GraphQl(err.to_string()))
    }

    /// Cancels a subscription by id; returns whether it existed.
    ///
    /// GraphQL is legacy and planned for removal in 0.4.
    #[cfg(feature = "graphql")]
    #[deprecated(note = "GraphQL is legacy; use DQL APIs. Removal is planned for 0.4.")]
    pub fn graphql_unsubscribe(self: &Arc<Self>, id: u64) -> bool {
        self.graph
            .as_ref()
            .is_some_and(|graph| graph.graphql_unsubscribe(id))
    }

    /// Executes a JSON request and returns a JSON response.
    ///
    /// Ops: `ping`, `put`, `get`, `delete`, `scan`, `batch`, `flush`, plus
    /// DQL/GraphQL ops when the corresponding features are enabled.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] on malformed requests or storage failure.
    #[allow(clippy::too_many_lines, reason = "one match arm per envelope op")]
    #[allow(deprecated, reason = "dispatches the legacy GraphQL request envelope")]
    pub fn execute(self: &Arc<Self>, request: &str) -> Result<String, CoreError> {
        self.executed.fetch_add(1, Ordering::Relaxed);
        let req: WireRequest =
            serde_json::from_str(request).map_err(|err| CoreError::BadRequest(err.to_string()))?;
        let response = match req {
            WireRequest::Ping => serde_json::json!({
                "ok": true,
                "instance": self.id.to_string(),
                "tenant": self.tenant,
                "backend": self.store.name(),
            }),
            WireRequest::Put { key, value } => {
                self.put(&key, value.as_bytes())?;
                serde_json::json!({ "ok": true })
            }
            WireRequest::Get { key } => {
                let value = self
                    .get(&key)?
                    .map(|b| String::from_utf8_lossy(&b).into_owned());
                serde_json::json!({ "ok": true, "value": value })
            }
            WireRequest::Delete { key } => {
                self.delete(&key)?;
                serde_json::json!({ "ok": true })
            }
            WireRequest::Scan { prefix, limit } => {
                let pairs = self.scan(&prefix, limit.unwrap_or(DEFAULT_SCAN_LIMIT))?;
                let pairs: Vec<serde_json::Value> = pairs
                    .into_iter()
                    .map(|(k, v)| {
                        serde_json::json!({
                            "key": k,
                            "value": String::from_utf8_lossy(&v).into_owned(),
                        })
                    })
                    .collect();
                serde_json::json!({ "ok": true, "pairs": pairs })
            }
            WireRequest::Batch { puts, deletes } => {
                let mut batch = WriteBatch::new();
                for entry in &puts {
                    batch.put(
                        DEFAULT_PARTITION,
                        entry.key.as_bytes(),
                        entry.value.as_bytes(),
                    );
                }
                for key in &deletes {
                    batch.delete(DEFAULT_PARTITION, key.as_bytes());
                }
                self.write_batch(&batch)?;
                serde_json::json!({ "ok": true, "applied": batch.len() })
            }
            WireRequest::Flush => {
                self.flush()?;
                serde_json::json!({ "ok": true })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlQuery { query, variables } => {
                let data = self.dql_query_with_variables(&query, &variables)?;
                serde_json::json!({ "ok": true, "data": data })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlMutate { query } => {
                let uids = self.dql_mutate_json(&query)?;
                let uids: serde_json::Value =
                    serde_json::from_str(&uids).map_err(|err| CoreError::Query(err.to_string()))?;
                serde_json::json!({ "ok": true, "uids": uids })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlUpsert { query, variables } => {
                let uids = self.dql_upsert_json(&query, &variables)?;
                let uids: serde_json::Value =
                    serde_json::from_str(&uids).map_err(|err| CoreError::Query(err.to_string()))?;
                serde_json::json!({ "ok": true, "uids": uids })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlAlter { schema } => {
                self.dql_alter(&schema)?;
                serde_json::json!({ "ok": true })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlSchema => serde_json::json!({
                "ok": true,
                "schema": self.dql_schema()?,
            }),
            #[cfg(feature = "query")]
            WireRequest::DqlSchemaPlan { schema } => serde_json::json!({
                "ok": true,
                "plan": self.dql_schema_plan(&schema)?,
            }),
            #[cfg(feature = "query")]
            WireRequest::DqlSchemaDiff { schema } => serde_json::json!({
                "ok": true,
                "diff": self.dql_schema_diff(&schema)?,
            }),
            #[cfg(feature = "query")]
            WireRequest::DqlSchemaApplyDesired {
                schema,
                confirm_changes,
            } => serde_json::json!({
                "ok": true,
                "result": self.dql_schema_apply_desired(&schema, confirm_changes)?,
            }),
            #[cfg(feature = "query")]
            WireRequest::DqlDropPredicate { predicate, confirm } => {
                self.dql_drop_predicate(&predicate, confirm)?;
                serde_json::json!({ "ok": true })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlDropType { type_name, confirm } => {
                self.dql_drop_type(&type_name, confirm)?;
                serde_json::json!({ "ok": true })
            }
            #[cfg(feature = "query")]
            WireRequest::DqlMigrate {
                id,
                schema,
                confirm_changes,
            } => serde_json::json!({
                "ok": true,
                "migration": self.dql_migrate(&id, &schema, confirm_changes)?,
            }),
            #[cfg(feature = "query")]
            WireRequest::DqlMigrations => serde_json::json!({
                "ok": true,
                "result": self.dql_migrations()?,
            }),
            #[cfg(feature = "graphql")]
            WireRequest::SetGraphqlSchema { sdl } => {
                self.set_graphql_schema(&sdl)?;
                serde_json::json!({ "ok": true })
            }
            #[cfg(feature = "graphql")]
            WireRequest::GraphqlSchema => {
                serde_json::json!({ "ok": true, "sdl": self.graphql_schema() })
            }
            #[cfg(feature = "graphql")]
            WireRequest::Graphql {
                query,
                operation,
                variables,
                headers,
            } => {
                let variables = variables.unwrap_or_else(|| serde_json::json!({}));
                let headers = headers.unwrap_or_default();
                let response = self.graphql(&query, operation.as_deref(), variables, &headers)?;
                serde_json::json!({ "ok": true, "response": response })
            }
            #[cfg(feature = "graphql")]
            WireRequest::GraphqlSubscribe {
                query,
                variables,
                headers,
                poll_ms,
            } => {
                let variables = variables.unwrap_or_else(|| serde_json::json!({}));
                let headers = headers.unwrap_or_default();
                let interval = Duration::from_millis(poll_ms.unwrap_or(DEFAULT_GRAPHQL_POLL_MS));
                let subscription = self.graphql_subscribe(&query, variables, &headers, interval)?;
                let initial = subscription.initial();
                let id = subscription.into_id();
                serde_json::json!({ "ok": true, "id": id, "response": initial })
            }
            #[cfg(feature = "graphql")]
            WireRequest::GraphqlNext { id, wait_ms } => {
                let wait = Duration::from_millis(wait_ms.unwrap_or(0)).min(MAX_GRAPHQL_WAIT);
                match self.graphql_next(id, wait)? {
                    SubscriptionEvent::Changed(response) => serde_json::json!({
                        "ok": true, "changed": true, "closed": false, "response": response
                    }),
                    SubscriptionEvent::Unchanged => serde_json::json!({
                        "ok": true, "changed": false, "closed": false
                    }),
                    SubscriptionEvent::Closed => serde_json::json!({
                        "ok": true, "changed": false, "closed": true
                    }),
                }
            }
            #[cfg(feature = "graphql")]
            WireRequest::GraphqlUnsubscribe { id } => {
                let removed = self.graphql_unsubscribe(id);
                serde_json::json!({ "ok": true, "removed": removed })
            }
        };
        serde_json::to_string(&response).map_err(|err| CoreError::BadRequest(err.to_string()))
    }
}

impl Drop for Instance {
    /// Graceful close: flushes the backend. Failures are logged; use
    /// [`Instance::flush`] beforehand when the result matters.
    fn drop(&mut self) {
        if let Err(err) = self.store.close() {
            tracing::warn!(instance = %self.id, error = %err, "close flush failed");
        } else {
            tracing::debug!(instance = %self.id, "closed");
        }
    }
}

/// One staged put inside a `batch` envelope request.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PutEntry {
    /// Key bytes (UTF-8).
    key: String,
    /// Value bytes (UTF-8).
    value: String,
}

/// JSON request envelope.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum WireRequest {
    /// Liveness probe.
    Ping,
    /// Raw key write.
    Put {
        /// Key bytes (UTF-8).
        key: String,
        /// Value bytes (UTF-8).
        value: String,
    },
    /// Raw key read.
    Get {
        /// Key bytes (UTF-8).
        key: String,
    },
    /// Raw key delete.
    Delete {
        /// Key bytes (UTF-8).
        key: String,
    },
    /// Prefix scan.
    Scan {
        /// Key prefix (UTF-8).
        #[serde(default)]
        prefix: String,
        /// Max pairs (defaults to [`DEFAULT_SCAN_LIMIT`], clamped).
        #[serde(default)]
        limit: Option<usize>,
    },
    /// Atomic multi-write.
    Batch {
        /// Puts to apply.
        #[serde(default)]
        puts: Vec<PutEntry>,
        /// Keys to delete.
        #[serde(default)]
        deletes: Vec<String>,
    },
    /// Durability fence.
    Flush,
    /// DQL query.
    #[cfg(feature = "query")]
    DqlQuery {
        /// DQL query text.
        query: String,
        /// Scalar DQL variables, keyed by variable name.
        #[serde(default)]
        variables: serde_json::Value,
    },
    /// DQL set/delete mutation.
    #[cfg(feature = "query")]
    DqlMutate {
        /// DQL mutation text.
        query: String,
    },
    /// DQL query with conditional mutation blocks.
    #[cfg(feature = "query")]
    DqlUpsert {
        /// Upsert block text.
        query: String,
        /// Scalar variables for the query block.
        #[serde(default)]
        variables: serde_json::Value,
    },
    /// Additive/updating DQL schema text.
    #[cfg(feature = "query")]
    DqlAlter {
        /// Schema text.
        schema: String,
    },
    /// Inspect active DQL schema.
    #[cfg(feature = "query")]
    DqlSchema,
    /// Validate and preview a DQL schema update.
    #[cfg(feature = "query")]
    DqlSchemaPlan {
        /// Proposed schema text.
        schema: String,
    },
    /// Compare complete desired schema and active schema.
    #[cfg(feature = "query")]
    DqlSchemaDiff {
        /// Full desired schema text.
        schema: String,
    },
    /// Apply complete desired schema, requiring explicit confirmation for
    /// changes and drops.
    #[cfg(feature = "query")]
    DqlSchemaApplyDesired {
        /// Full desired schema text.
        schema: String,
        /// Acknowledge destructive drops and changes.
        #[serde(default)]
        confirm_changes: bool,
    },
    /// Drop a predicate and its data.
    #[cfg(feature = "query")]
    DqlDropPredicate {
        /// Unnamespaced predicate name.
        predicate: String,
        /// Explicit data-loss confirmation.
        #[serde(default)]
        confirm: bool,
    },
    /// Drop a type definition without deleting membership edges.
    #[cfg(feature = "query")]
    DqlDropType {
        /// Unnamespaced type name.
        type_name: String,
        /// Explicit confirmation.
        #[serde(default)]
        confirm: bool,
    },
    /// Apply one ordered, checksummed DQL schema migration.
    #[cfg(feature = "query")]
    DqlMigrate {
        /// Sortable migration identifier.
        id: String,
        /// DQL schema text.
        schema: String,
        /// Explicitly approve changes to existing schema definitions.
        #[serde(default)]
        confirm_changes: bool,
    },
    /// List applied DQL schema migrations.
    #[cfg(feature = "query")]
    DqlMigrations,
    /// Install/replace the embedded GraphQL schema.
    #[cfg(feature = "graphql")]
    SetGraphqlSchema {
        /// Original user SDL.
        sdl: String,
    },
    /// Read the installed GraphQL SDL.
    #[cfg(feature = "graphql")]
    GraphqlSchema,
    /// Execute a GraphQL query or mutation.
    #[cfg(feature = "graphql")]
    Graphql {
        /// GraphQL document.
        query: String,
        /// Optional operation name.
        #[serde(default)]
        operation: Option<String>,
        /// Optional variables object.
        #[serde(default)]
        variables: Option<serde_json::Value>,
        /// Optional auth headers.
        #[serde(default)]
        headers: Option<HashMap<String, String>>,
    },
    /// Create a poll-based GraphQL subscription.
    #[cfg(feature = "graphql")]
    GraphqlSubscribe {
        /// GraphQL subscription document.
        query: String,
        /// Optional variables object.
        #[serde(default)]
        variables: Option<serde_json::Value>,
        /// Optional auth headers.
        #[serde(default)]
        headers: Option<HashMap<String, String>>,
        /// Poll interval in milliseconds.
        #[serde(default)]
        poll_ms: Option<u64>,
    },
    /// Poll a GraphQL subscription.
    #[cfg(feature = "graphql")]
    GraphqlNext {
        /// Subscription id.
        id: u64,
        /// Maximum wait in milliseconds.
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    /// Cancel a GraphQL subscription.
    #[cfg(feature = "graphql")]
    GraphqlUnsubscribe {
        /// Subscription id.
        id: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_to_memory() {
        let cfg = InstanceConfig::from_json("{}").expect("parse");
        assert!(cfg.data_dir.is_none());
        assert_eq!(cfg.tenant, "default");
        assert!(InstanceConfig::from_json("{\"nope\": 1}").is_err());
    }

    #[test]
    fn ping_reports_identity() {
        let db = Instance::open(InstanceConfig::memory()).expect("open");
        let res: serde_json::Value =
            serde_json::from_str(&db.execute("{\"op\":\"ping\"}").expect("exec")).expect("json");
        assert_eq!(res["ok"], true);
        assert_eq!(res["instance"], db.id().to_string());
        assert_eq!(res["backend"], "memory");
        assert_eq!(db.executed(), 1);
    }

    #[test]
    fn typed_crud_and_scan() {
        let db = Instance::open(InstanceConfig::memory()).expect("open");
        db.put("user:1", b"Ada").expect("put");
        db.put("user:2", b"Bob").expect("put");
        db.put("post:1", b"hi").expect("put");
        let users = db.scan("user:", 10).expect("scan");
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].0, "user:1");
        assert_eq!(db.scan("user:", 1).expect("scan").len(), 1);
        db.delete("user:1").expect("delete");
        assert_eq!(db.scan("user:", 10).expect("scan").len(), 1);
        assert_eq!(db.delete_range("user:", "user;").expect("range"), 1);
        assert!(
            db.scan("", 10)
                .expect("scan")
                .iter()
                .all(|(k, _)| k == "post:1")
        );
        db.flush().expect("flush");
    }

    #[test]
    fn envelope_batch_is_atomic() {
        let db = Instance::open(InstanceConfig::memory()).expect("open");
        let res: serde_json::Value = serde_json::from_str(
            &db.execute(
                "{\"op\":\"batch\",\"puts\":[{\"key\":\"a\",\"value\":\"1\"},{\"key\":\"b\",\"value\":\"2\"}],\"deletes\":[\"zz\"]}",
            )
            .expect("exec"),
        )
        .expect("json");
        assert_eq!(res["applied"], 3);
        let scan: serde_json::Value = serde_json::from_str(
            &db.execute("{\"op\":\"scan\",\"prefix\":\"\"}")
                .expect("exec"),
        )
        .expect("json");
        assert_eq!(scan["pairs"].as_array().expect("array").len(), 2);
    }
}
