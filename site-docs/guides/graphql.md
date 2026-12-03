# GraphQL data layer

**Legacy transition guide:** new applications should use DQL. The Rust core's
GraphQL API is an opt-in compatibility feature and is planned for removal in
the 0.4 breaking release. GraphQL APIs are deprecated now; 0.3 is the
transition release. Node and Python keep the existing methods during the
transition.
See the [DQL guide](dql.md) and
[DQL embedding examples](../embedding/queries.md).

Status in 0.2.1: the GraphQL engine ships as a library
(`datastreamdb-graphql`) and is exposed through embedded instances
(`set_graphql_schema` / `graphql` / `graphql_subscribe`). The standalone
server has no public `/graphql` route — the
[Admin API](admin.md) speaks GraphQL over HTTP. See
the [embedded DQL reference](../embedding/queries.md) for the graph model and
[embedded compatibility notes](../embedding/queries.md#legacy-graphql-compatibility).

What the crates do:

- **Schema generation**: ingest a GraphQL schema, complete it the
  way the upstream implementation does, and emit the generated
  DataStreamDB schema + SDL.
- **`@auth` rules**: JWT validation (HS/RS) plus static and RBAC
  rule evaluation for queries.
- **Resolvers**: GraphQL operations rewrite to DQL and execute
  against `datastreamdb-query` (queries, mutations with conditions).
- **Subscriptions**: a poll-based hub. Embedded instances expose it as a
  handle (`graphql_subscribe` / `graphql_next`); the WebSocket transport is
  not implemented.

Rustdoc on `datastreamdb-graphql` is the API reference.
