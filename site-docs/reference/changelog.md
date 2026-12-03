# Changelog

## 0.3.0

DQL-first transition release:

- Embedded instances remain schemaless by default; DQL schema inspection,
  desired-state diffs and applies, confirmed drops, and ordered checksummed
  migrations are available when applications want schema management.
- DQL supports scalar query variables, conditional upserts, wildcard deletes,
  and explicit facet replacement semantics across the embedded APIs.
- Vector predicates support exact `similar_to` search and opt-in persistent
  HNSW indexes, with mutation invalidation and backup/restore coverage.
- Expanded Rust, Node, Python, and C APIs, examples, and beginner-oriented
  documentation.
- GraphQL remains a deprecated compatibility path for this transition release;
  removal is planned for the breaking 0.4 release.

## 0.2.1

Patch release:

- ACL admin reads now see their own writes; duplicate user and group checks no
  longer race a just-committed mutation.
- `commit` waits for the local applier to reach the commit timestamp before
  returning, so the next read sees the committed write.
- Documentation: DQL/GraphQL-first embedded guides, complete per-language
  tutorial programs, schema and directive references, and a custom landing page.

## 0.2.0

Embedded graph mode:

- DQL relationship traversal and nested pattern/filter queries.
- DQL set/delete mutations with local UID allocation.
- Additive/updating schema alters with index rebuilds.
- GraphQL queries and mutations from user SDL.
- Poll-based GraphQL subscriptions with sync and async helpers.
- Schema history, GraphQL SDL, and timestamp recovery persisted for fjall
  directories.
- Rust, TypeScript, Python, and C-envelope APIs; expanded embedding docs.

Embedded graph mode is single-node. Clustering, ACL, namespaces, WebSocket
subscriptions, drop operations, and vector indexes remain server/future work.

## 0.1.0

First packaged release: DataStreamDB ported to Rust.

**Standalone servers** (`zero`, `alpha`):

- DQL queries, mutations (RDF/JSON), upserts over gRPC, schema
  alters, drops, commit/abort.
- GraphQL admin slice at `POST /admin`: `health`, `backup`,
  `export`, `restore`, `addNamespace`, `deleteNamespace`.
- Multi-tenancy: namespaces with isolated schemas and
  guardians/groot per tenant.
- ACL (login, JWT, predicate rules, guardian bootstrap), audit
  log, backup/export encryption.
- Backup/restore/export over local dirs and S3/MinIO (HTTP),
  with manifest chains and drop records.
- `bulk`/`live` loaders, file-sink CDC, multi-zero join.

**Embedded**:

- In-process isolated instances from Rust, TypeScript, Python,
  and C with `put`/`get`/`delete`/`scan`/`batch`/`flush`.
- In-memory and persistent (fjall) backends.

See [Limitations](limitations.md) for what the current release does not do.
