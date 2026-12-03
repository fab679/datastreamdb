---
title: Concepts
---

# Concepts

Start with [How DataStreamDB works](how-it-works.md) for the big picture, then
use these pages to understand each part of the graph model and runtime.

| Idea | What it answers |
|---|---|
| [Instances](instances.md) | What is one database, and how do memory and persistent instances differ? |
| [Predicates and schema](schema.md) | How do facts get typed, indexed, and made queryable? |
| [Relationships and facets](relationships.md) | How do nodes connect, and where do relationship properties belong? |
| [Timestamps and transactions](transactions.md) | When does a write become visible, and how are conflicts handled? |
| [Namespaces and sharding](namespaces.md) | How do standalone deployments organize data across tenants? |

## One engine, two deployment modes

Both modes use the same graph model and DQL query/mutation semantics. The
difference is what surrounds the engine:

- **Standalone** adds zero, alpha, Raft groups, ACL, namespaces, and HTTP/gRPC
  frontends. Use it when several clients need to share data or server
  operations are required.
- **Embedded** opens an `Instance` inside your process with no servers and no
  ports. Use it when one application owns its data and wants graph queries
  without operational surface.

Embedded instances are single-node: one writer, no Raft, no ACL, and no
namespaces. GraphQL is retained as a deprecated compatibility path; new
applications should use DQL. Individual pages call out any other differences.
