---
title: Embedded quickstart
---

# Embedded quickstart

This short Rust program opens an in-memory database, creates two nodes, links
them, and queries the relationship. It needs no server, port, or database
directory.

## 1. Create a project

```sh
cargo new first-graph
cd first-graph
cargo add datastreamdb-core
```

## 2. Add the graph

Replace `src/main.rs` with:

```rust
use datastreamdb_core::{Instance, InstanceConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Instance::open(InstanceConfig::memory())?;

    // Schema is optional for scalar writes. Declare an index for eq(name, ...)
    // and a UID predicate for the relationship.
    db.dql_alter(
        "name: string @index(exact) .\nknows: [uid] @reverse .",
    )?;

    db.dql_mutate(
        r#"{
            set {
                _:ada <name> "Ada" .
                _:grace <name> "Grace" .
                _:ada <knows> _:grace .
            }
        }"#,
    )?;

    let people = db.dql_query(
        r#"{ people(func: eq(name, "Ada")) { uid name knows { uid name } } }"#,
    )?;
    println!("{people}");

    Ok(())
}
```

Run it:

```sh
cargo run
```

The result is JSON containing Ada and the related Grace node. The exact UIDs
are assigned by the database, so they can differ between runs.

For example:

```json
{
  "people": [
    {
      "uid": "0x2",
      "name": "Ada",
      "knows": [{ "uid": "0x3", "name": "Grace" }]
    }
  ]
}
```

Your actual UIDs may be different.

## 3. Understand what happened

1. `InstanceConfig::memory()` created an isolated database that lasts until
   the last `Instance` handle is dropped.
2. `dql_alter` declared `name` as searchable and `knows` as a UID
   relationship. The `@reverse` index enables traversal from Grace back to
   Ada.
3. `dql_mutate` wrote two scalar facts and one relationship in a single
   mutation.
4. `dql_query` found Ada using the exact index on `name`, then followed the
   `knows` edge to Grace.

You can write scalar predicates without first declaring them. Add schema when
you need an index, a typed UID relationship, reverse traversal, or named types.
See [the graph model](../concepts/how-it-works.md) for the full picture.

## Keep data after the program exits

The in-memory example is intentionally temporary. For a persistent database,
open an instance with a data directory instead:

```rust
let config = InstanceConfig::from_json(r#"{"data_dir":"./data"}"#)?;
let db = Instance::open(config)?;
```

Keep the directory private to this instance and do not open it from two live
instances at once. The [instances guide](../concepts/instances.md) explains
storage and lifecycle.

## Continue

- Use the same DQL from [TypeScript](../embedding/typescript.md),
  [Python](../embedding/python.md), or [C](../embedding/c.md).
- Learn the language in the [DQL guide](../guides/dql.md).
- Build a larger dataset in the [movie graph tutorial](../tutorials/movies-dql.md).
- Choose [standalone mode](quickstart.md) if you need a shared server.
