---
title: How DataStreamDB works
---

# How DataStreamDB works

DataStreamDB is a graph database. It stores facts about nodes and the
relationships between them, then uses DQL to write and read those facts.

## Start with the graph

Each fact has a subject, a predicate, and an object:

```text
<subject> <predicate> <object> .
```

For example:

```text
_:ada <name> "Ada" .
_:ada <knows> _:grace .
_:grace <name> "Grace" .
```

- A **node** is identified by a UID. A blank label such as `_:ada` is a
  convenient name for a new node in one mutation.
- A **predicate** is a named fact such as `name` or `knows`.
- A **scalar value** is data on a node: a string, number, date, or other
  supported value.
- A **relationship** is a predicate whose value is another node's UID.
- A **facet** is a key/value property on one relationship, such as a cast
  member's role in one movie.

See [predicates and schema](schema.md) and
[relationships and facets](relationships.md) for details.

## Follow one write

When an application calls `dql_mutate`, DataStreamDB:

1. Parses the DQL mutation.
2. Resolves blank-node labels and validates values against declared schema,
   where schema exists.
3. Updates the graph's posting data and the maintained structures needed for
   indexes, reverse edges, counts, and facets.
4. Commits the mutation. In embedded mode, the call commits synchronously
   before returning.

Scalar predicates can be written before a schema is declared. Add schema when
you need a typed UID relationship, an index for a query root, reverse
traversal, or named type metadata. Schema is opt-in, not a prerequisite for
creating a database.

## Follow one query

When an application calls `dql_query`, DataStreamDB:

1. Parses the query and its root function, such as `eq(name, "Ada")`.
2. Uses a declared index when that root function requires one.
3. Reads matching UIDs and traverses requested predicates and relationships.
4. Applies filters, ordering, and pagination.
5. Returns the result as JSON to the client API.

For example, `friend { name }` follows a UID edge and reads the related node;
it is not a join performed by the application. Vector queries use
`similar_to`; exact search is the default, with persisted approximate HNSW
available when `ef` is supplied. See the [DQL guide](../guides/dql.md).

## The components

| Component | Responsibility |
|---|---|
| **Client API** | Rust, TypeScript, Python, C, HTTP, or gRPC entry point. |
| **DQL parser** | Turns schema, query, and mutation text into structured operations. |
| **Query and mutation engine** | Executes graph reads, traversals, filters, and writes. |
| **Posting engine** | Stores graph facts and maintains indexes and relationship structures. |
| **Storage backend** | Keeps posting data in memory or in a persistent directory. |

A **posting list** is an internal list that helps map a predicate or indexed
value to the UIDs that contain it. The posting engine maintains these lists so
queries do not need to scan every graph fact. Applications normally work with
DQL and do not read posting lists directly.

For most applications, use the DQL APIs and let the engine manage the
components. The raw key/value API is separate from the graph model.

## Choose where the components run

### Embedded

```text
Your application
└── DataStreamDB Instance
    └── DQL → query/mutation engine → posting engine → memory or directory
```

The database runs in the same process as the application. There is no network
hop or server to deploy. Embedded mode is single-node and uses one writer.
Use it for local application data, tools, and agents that can own an instance.

### Standalone

```text
Application → HTTP/gRPC → alpha / worker → posting engine → storage
                            ↕
                    zero coordinates the cluster
```

Clients connect to a service. The standalone deployment adds cluster
coordination, Raft groups, ACL, and namespaces. Use it when multiple clients
need a shared database or you need server-side operational features.

Both modes use the same core graph model and DQL concepts. Their operational
capabilities are different; see [instances](instances.md) and
[namespaces and sharding](namespaces.md).

## Ontology is schema, not inference

For the current product scope, an application's ontology is its DQL schema:
predicate types, indexes, reverse-edge declarations, and named types. Named
types help organize and expand data; they do not enable OWL/RDFS reasoning or
infer new facts.

Schema changes are explicit. `dql_alter` is patch-style; schema inspection,
desired-state diff/apply, ordered migrations, and confirmed predicate/type
drops are available through the embedded APIs. Destructive changes require
careful review and a backup because they do not provide rollback.

## Continue

- [Predicates and schema](schema.md)
- [Relationships and facets](relationships.md)
- [Timestamps and transactions](transactions.md)
- [DQL guide](../guides/dql.md)
- [Reference architecture and crate map](../reference/architecture.md)
