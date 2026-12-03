# Limitations (0.3.0)

What is out of scope or has current constraints:

- **Embedded graph mode is single-node**: no Raft/zero/worker, ACL, or
  namespaces. Use the standalone servers for those.
- **Schema lifecycle**: schema plans are advisory. Destructive desired-state
  applies and explicit drops require confirmation, but do not provide rollback
  or transactional index rebuilds. Review diffs and back up before destructive
  changes; see [schema management](../embedding/queries.md#schema-schemaless-by-default-opt-in-and-evolvable).
- **Embedded GraphQL scope**: queries, mutations, and poll-based subscriptions,
  including `@auth` (JWT HS/RS validation plus static and RBAC rule
  evaluation). No WebSocket push, `@custom` HTTP/lambda resolvers, remote
  schemas, or JWK fetch. GraphQL APIs are deprecated for the 0.3 transition
  and planned for removal in 0.4; use DQL for new applications.
- **Admin epic remainder**: schema/config/user/group mutations,
  drain, shutdown, async backup tasks with task ids,
  all-namespaces export, list-backups.
- **S3 HTTPS**: HTTP endpoints only; TLS needs a rustls build.
  Live-MinIO compatibility is unverified.
- **Embedding errors**: direct methods use language-native errors; stable JSON
  error codes are available through the `execute_result` variants.
- **CDC**: file sink only (no Kafka).
- **Storage**: no encrypted WAL.
- **Loaders**: no remote live-load, no sharded bulk.
- **GraphQL server extras**: no JWK fetch.
- **Testing**: no Jepsen runs yet.

Anything else that misbehaves is a bug — report it with the command,
its output, and the server logs.
