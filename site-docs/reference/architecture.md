# Architecture

This page maps the runtime concepts to the Rust workspace for contributors.
For the beginner-level explanation, start with
[How DataStreamDB works](../concepts/how-it-works.md).

## Runtime paths

### Embedded

```text
Rust / TypeScript / Python / C application
  → Instance API (datastreamdb-core / FFI bindings)
  → DQL parser and query/mutation execution
  → task and posting engines
  → in-memory or fjall storage
```

Embedded mode does not start a frontend server or make a network request.
Bindings call the same core instance API; C crosses the FFI boundary.

### Standalone

```text
HTTP / gRPC client
  → frontend
  → worker and Raft group
  → posting engine
  → storage backend

zero coordinates cluster metadata and timestamp leases
```

The standalone path adds transport, cluster coordination, and server
operations around the graph engine.

## Crate map

| Layer | Main crates | Responsibility |
|---|---|---|
| Application interfaces | `datastreamdb-core`, `datastreamdb-ffi`, `bindings/{node,python}` | Embedded instances, C ABI, and language bindings. |
| Transport and service | `datastreamdb-frontend`, `datastreamdb-server`, `datastreamdb-proto` | HTTP/gRPC endpoints, server binaries, and wire messages. |
| DQL and query | `datastreamdb-dql`, `datastreamdb-query`, `datastreamdb-task` | DQL parsing/AST, query and mutation execution, posting tasks and vector search. |
| GraphQL compatibility | `datastreamdb-graphql` | Legacy schema generation and GraphQL resolvers; deprecated for new applications. |
| Graph storage | `datastreamdb-posting`, `datastreamdb-schema`, `datastreamdb-store` | Posting lists, schema history, transactions, and storage backends. |
| Data primitives | `datastreamdb-codec`, `datastreamdb-tok`, `datastreamdb-types`, `datastreamdb-x`, `datastreamdb-xidmap`, `datastreamdb-algo`, `datastreamdb-chunker`, `datastreamdb-lex` | Value encodings, tokenizers, types, key formats, UID mapping, chunking, lexing, and shared algorithms. |
| Cluster | `datastreamdb-worker`, `datastreamdb-raft` | Standalone worker execution and replicated groups. |
| Operations | `datastreamdb-backup`, `datastreamdb-loader`, `datastreamdb-filestore`, `datastreamdb-acl`, `datastreamdb-audit`, `datastreamdb-enc` | Backup, ingest, file storage, authorization, auditing, and encryption. |

The Rust API and crate ownership are documented in the crate rustdocs. The
developer [project map](https://github.com/fab679/datastreamdb/blob/master/docs/PROJECT_MAP.md)
tracks Go-package parity.

## Important boundaries

- DQL is the recommended query and mutation language. The GraphQL crate is a
  deprecated compatibility surface.
- New instances are schemaless. Scalar predicates can be written before a
  schema; declare indexes and UID relationship types when the query needs them.
- DQL vector search is exact by default. A positive `ef` opts into persisted,
  approximate HNSW; vector graph sidecars use posting storage and participate
  in backup/restore.
- The low-level `datastreamdb-tok` `VectorIndex` factory is a separate
  interface and has not yet been adapted to DQL's persistent HNSW path.
- Process-wide caches must not mix database contents across instances. The
  HNSW query cache uses weak engine references, instance-keyed entries, and a
  fixed size bound.

## Design rules

- **Go parity** unless a concrete safety or compatibility reason requires a
  documented difference.
- **Embeddable core**: engine code does not assume a server or network.
- **Fail closed**: authorization failures deny access; audit and encryption
  require explicit configuration.
- **Instance isolation**: shared process caches may accelerate work but must
  remain keyed to the owning engine.
- **Small modules**: split implementation files before they become difficult
  to review and test.
