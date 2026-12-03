---
title: Embedding overview
---

# Embed DataStreamDB

Embedding runs the database inside your application. Your process opens an
`Instance`, calls DQL directly, and owns the instance lifecycle. There is no
server process or network hop.

If you are new to DataStreamDB, start with the
[embedded quickstart](../get-started/embedded-quickstart.md) and
[how it works](../concepts/how-it-works.md).

| Language | Handle | Install |
|---|---|---|
| Rust | `Arc<Instance>` | `cargo add datastreamdb-core` |
| TypeScript | `Instance` class | `npm install @datastreamdb/core` |
| Python | `datastreamdb.Instance` | `pip install datastreamdb` |
| C | `datastreamdb_handle_t*` | release asset: `libdatastreamdb_ffi.a` + `datastreamdb.h` |

## Capabilities

| Capability | Embedded | Standalone |
|---|---|---|
| DQL queries, relationships, and pattern filters | Yes | Yes |
| DQL set/delete mutations | Yes | Yes |
| Optional schema, patch-style alters, and indexes | Yes | Yes |
| Embedded schema plans, migrations, desired-state applies, confirmed drops | Yes | Direct schema changes via `/alter` |
| Query variables and guarded upserts | Yes | Yes (guarded query-plus-mutation upserts use gRPC) |
| Exact vector search and opt-in HNSW | Yes | Yes |
| Multiple isolated instances in one process | Yes | N/A |
| Multi-node Raft, ACL, and namespaces | No | Yes |
| GraphQL compatibility | Deprecated for new applications | Admin GraphQL only (`POST /admin`); no `/graphql` data route |
| GraphQL subscriptions | Poll-based only | Poll-based only; no WebSocket transport |

!!! note "DQL is the recommended interface"
    New applications should use DQL. GraphQL remains only for transition
    compatibility and is planned for removal in the 0.4 breaking release.
    Choose standalone mode if you need clustering, ACL, or namespaces.

## Configuration

Instances open from a JSON object. Unknown fields are rejected so hosts fail
fast on version skew.

```json
{ "data_dir": "/var/lib/app/graph-a", "tenant": "default" }
```

| Field | JSON type | Default | Meaning |
|---|---|---|---|
| `data_dir` | string path or `null` | `null` | `null`/omitted = pure in-memory backend. A path = persistent fjall backend. |
| `tenant` | string | `"default"` | Label used in logs, metrics, and responses. It is **not** a data-isolation boundary. |

- One directory per live instance. The persistent backend takes an exclusive
  `LOCK`; a second open of the same directory fails until the first closes.
- Instances are isolated by handle. Two `Instance` objects never share keys,
  even when both use the in-memory backend.
- Use separate instances (and separate directories) for separate tenants or
  applications.

## First steps

Follow the [embedded quickstart](../get-started/embedded-quickstart.md) for a
complete Rust example. It opens an instance, declares the minimum schema,
writes a relationship, and queries it. The same DQL model works in the other
language bindings.

## Data model

Data is stored as predicates and nodes, as in standalone mode:

- Scalar predicates auto-derive on first mutation.
- UID relationships, reverse edges, and indexes need a schema alter. A named
  `type` declaration adds field awareness for expansion/cascade.
- `type(Name)` selects nodes by `datastreamdb.type`; legacy GraphQL mutations
  set it automatically, while DQL mutations set the edge explicitly.
- Facets describe an edge, not a node.

Schema is optional, not a mandatory initialization step. See
[schema management](queries.md#schema-schemaless-by-default-opt-in-and-evolvable)
for the patch, migration, and desired-state workflows.

The shared model is explained in [Concepts](../concepts/index.md). The full
type and tokenizer table is in the
[embedded DQL reference](queries.md#supported-types).

## Error handling

Direct operation methods keep idiomatic errors. For agents and clients that
need stable machine-readable errors, use `executeResult` (Node),
`execute_result` (Python), `execute_result_json` (Rust), or
`datastreamdb_execute_result` (C). It returns
`{"ok":true,"result":...}` or
`{"ok":false,"error":{"code":"...","message":"..."}}`. Error codes are
`bad_request`, `storage_error`, `query_error`, `schema_error`,
`posting_error`, and `graphql_error`.

| Binding | Failure surface |
|---|---|
| Rust | `Result<_, datastreamdb_core::CoreError>` |
| TypeScript | thrown `Error` |
| Python | `RuntimeError` |
| C | non-zero status code + `datastreamdb_last_error()`, or the JSON result envelope |

Common failures:

- malformed JSON or unknown request fields (`bad request`)
- unknown `op`
- invalid config or unknown config fields
- storage/backend failure
- opening a persistent directory that is already locked

C status codes: `0` OK, `1` invalid argument, `2` config rejected, `3` engine
failure, `4` caught panic.

## Lifecycle and concurrency

- Rust `Instance::open` returns `Arc<Instance>`; clone the `Arc` for shared use.
- TypeScript runs blocking engine calls off the JS thread.
- Python releases the GIL around every engine call.
- C handles are `Send + Sync`; `datastreamdb_last_error` is thread-local.
- The last close/drop releases the instance’s file lock and flushes its backend.

## Language guides

- [Rust](rust.md) — `Instance`, DQL, threading, and errors.
- [TypeScript](typescript.md) — `Instance`, DQL, and JSON results.
- [Python](python.md) — `Instance`, DQL, and GIL handling.
- [C](c.md) — stable ABI, DQL request envelopes, and buffer ownership.

The low-level key/value methods (`put`, `get`, `scan`, `batch`) remain available
for hosts that need raw storage, but graph applications should use DQL. They
are documented separately in [Low-level key/value](key-value.md).
