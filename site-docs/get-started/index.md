---
title: Get started
---

# Get started

DataStreamDB stores graph-shaped data: records are nodes, and relationships
are first-class edges that you can follow in either direction. DQL is the
recommended language for defining schema, writing data, and querying it.

## Choose how to run it

| Choose | When it fits | Start here |
|---|---|---|
| **Embedded** | One application owns the data. No separate server or network connection is needed. | [Embedded quickstart](embedded-quickstart.md) |
| **Standalone** | Several clients need a shared service, or you need clustering, ACL, or namespaces. | [Standalone server quickstart](quickstart.md) |

Both modes use the same graph model and DQL concepts. Embedded mode is
single-node; standalone mode adds server processes and distributed operations.
See [how DataStreamDB works](../concepts/how-it-works.md) for the components
and request flow.

## A beginner's learning path

1. Run the [embedded quickstart](embedded-quickstart.md) and create your first
   relationship.
2. Learn the mental model in [How it works](../concepts/how-it-works.md),
   then read about [schema](../concepts/schema.md) and
   [relationships](../concepts/relationships.md).
3. Use the [DQL guide](../guides/dql.md) for queries, mutations, variables,
   deletes, facets, and vectors.
4. Follow a complete [movie graph tutorial](../tutorials/movies-dql.md).
5. Continue with the guide for your language: [Rust](../embedding/rust.md),
   [TypeScript](../embedding/typescript.md), [Python](../embedding/python.md),
   or [C](../embedding/c.md).

New databases are schemaless by default. You can write scalar values first,
then add only the indexes and relationship definitions your application
needs. Schema changes are explicit; see
[schema management](../embedding/queries.md#schema-schemaless-by-default-opt-in-and-evolvable).

## Need a different path?

- [Embedding overview](../embedding/index.md) compares language APIs and
  configuration.
- [Standalone operations](../guides/operations.md) covers running and
  operating server processes.
- [Standalone movie walkthrough](walkthrough.md) extends the server quickstart
  with schema, variables, backup, and delete operations.
- [DQL schema reference](../reference/schema.md) lists supported types,
  indexes, and directives.
- [Legacy GraphQL guide](../guides/graphql.md) is for applications migrating
  from the deprecated compatibility API.
