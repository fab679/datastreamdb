# Standalone server quickstart

This guide starts a local standalone DataStreamDB service and sends it DQL
over HTTP. Choose this path when you want a service that clients connect to.
For a database inside one application, begin with the
[embedded quickstart](embedded-quickstart.md) instead.

## What you will run

- **zero** coordinates cluster metadata and leases.
- **alpha** serves graph requests and stores the graph data.
- **HTTP** on `localhost:8080` receives schema, mutation, and query requests.

This quickstart uses one zero and one alpha on your machine. It is not a
production security or high-availability setup.

!!! tip "One-process alternative"
    `datastreamdb dev --data-dir /tmp/devdata` runs zero and alpha together in
    a single process on the same loopback ports. Use it when you do not need
    the two terminals below; every `curl` in this guide works unchanged.

## 1. Build the server

From the repository root:

```sh
cargo build --release -p datastreamdb-server
```

The binaries are written to `target/release/`.

## 2. Start zero

In the first terminal:

```sh
./target/release/zero --bootstrap
```

Keep this terminal open.

## 3. Start alpha

In a second terminal:

```sh
./target/release/alpha \
  --bootstrap \
  --zero 127.0.0.1:5080 \
  --postings /tmp/datastreamdb-postings \
  --wal /tmp/datastreamdb-wal
```

Keep this terminal open too. Wait for alpha to finish starting, then check its
HTTP health endpoint:

```sh
curl --fail http://localhost:8080/health
```

The response should contain `"status":"ok"`. If it does not, see
[troubleshooting](../guides/troubleshooting.md).

## 4. Declare the fields you need

In a third terminal, declare an exact index for name lookups and a relationship
that points from one person to another:

```sh
curl --fail -X POST http://localhost:8080/alter \
  -d 'name: string @index(exact) .
friend: [uid] @reverse .'
```

Schema is optional for basic scalar writes, but this query needs the `exact`
index and the `friend` relationship needs a UID predicate. Learn why in
[Predicates and schema](../concepts/schema.md).

## 5. Write two connected nodes

```sh
curl --fail -X POST 'http://localhost:8080/mutate?commitNow=true' \
  -H 'content-type: application/rdf' \
  -d '_:ada <name> "Ada" .
_:grace <name> "Grace" .
_:ada <friend> _:grace .'
```

The `_:ada` and `_:grace` labels identify new nodes within this mutation.
DataStreamDB assigns each node a UID and returns the assignments in the
response. `commitNow=true` makes the write visible before the request returns.

## 6. Query and follow the relationship

```sh
curl --fail -X POST http://localhost:8080/query \
  -d '{ people(func: eq(name, "Ada")) { uid name friend { uid name } } }'
```

The result contains Ada and Grace nested under `friend`. The UIDs are assigned
by the server, so their values may differ on your machine.

## Stop the local service

Press `Ctrl+C` in the alpha terminal, then in the zero terminal.

## Continue

- Follow the [movie graph walkthrough](walkthrough.md) for a larger example.
- Learn the DQL request shapes in the [DQL guide](../guides/dql.md).
- See [backups](../guides/backups.md) before relying on persistent data.
- Find the [admin API](../guides/admin.md) and
  [operations guide](../guides/operations.md) for server management.
