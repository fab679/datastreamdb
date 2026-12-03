---
title: Tutorials
---

# DQL tutorials

These end-to-end examples build on the [embedded quickstart](../get-started/embedded-quickstart.md)
and use DQL to define schema, write data, and query relationships. Each
tutorial is a standalone walkthrough with setup and expected results.

## Facets are relationship properties

A facet is a key/value property on an **edge**, not on a node:

```text
_:matrix <acted_in> _:keanu (role="Neo", billing=1) .
```

Here `acted_in` is the relationship, and `role`/`billing` describe that
specific movie→actor edge. Query them with `@facets(...)`:

```text
acted_in @facets(role, billing) { name }
```

Facets are a DQL feature. GraphQL in 0.2.1 does not expose facet syntax; model
relationship properties as nodes or separate predicates if you need them in
GraphQL.

---

## Choose a DQL tutorial

- [Movies with DQL](movies-dql.md): people, genres as nodes, relationships, cast facets.
- [TODO app with DQL](todo-dql.md): projects, tasks, tags, dates, assignment facets.
- [Orders with numeric facets](orders-dql.md): line-item facets, nested relationships, reverse lookups.

## Legacy GraphQL examples

GraphQL is retained as a deprecated compatibility path and is planned for
removal in the 0.4 breaking release. Use these examples only when maintaining
an existing GraphQL application:

- [Movies with GraphQL](movies-graphql.md)
- [TODO app with GraphQL](todo-graphql.md)

## How the tutorials are built

Each tutorial opens with a complete program for Python, TypeScript, and Rust:
install, create an instance, apply the schema, add data, run a query, and print
the result. The C tab shows the ABI lifecycle and links to the full C guide.

The per-language API is covered in [Embedding](../embedding/index.md); the
language and type reference is in the
[embedded DQL reference](../embedding/queries.md).

## Common gotchas

- DQL type declarations need **one field per line**.
- Mutations need a newline or `#` after the final `.` before `}`.
- Scalar predicates auto-derive; UID relationships, reverse edges, indexes, and
  types need schema.
- `type(Task)` requires `datastreamdb.type` edges unless the data came from a
  legacy GraphQL mutation.
- Legacy GraphQL subscriptions are poll-based; see the
  [GraphQL compatibility guide](../guides/graphql.md).
