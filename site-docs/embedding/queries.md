# Embedded DQL reference

This page is the detailed reference for embedded DQL schema, queries,
mutations, and variables. Embedded mode is single-node: it has no Raft, zero,
worker, ACL, or namespaces. Instances are isolated by handle, and graph data
lives in the instance's posting partition. The separate GraphQL section is
legacy compatibility; new applications should use DQL.

For complete movies, TODO, and orders walkthroughs, see
[Embedded tutorials](../tutorials/index.md).

## Schema: schemaless by default, opt-in and evolvable

A new embedded database does not require an ontology/schema. Basic scalar
predicates are auto-derived by mutations, Dgraph-style:

```text
{ set { _:a <name> "Ada" . } }
```

`name` becomes a scalar string predicate and `has(name)` works without any
schema. Use `dql_alter` to add or update definitions incrementally when you need:

- **UID/relationship predicates** (`friend: [uid]`); otherwise the engine may
  infer a scalar and reject the UID value.
- **Reverse edges** (`@reverse`) for `~friend` traversal.
- **Indexes** for `eq`, `term`, `hash`, `int`, and similar root functions.
- **Type definitions** for schema-aware expansion/cascade and GraphQL-derived
  schemas. The `type(Person)` root itself matches `datastreamdb.type` edges.

```text
name: string @index(exact, term) .
age: int @index(int) .
friend: [uid] @reverse .
type Person {
    name
    age
    friend
}
```

Apply it once per instance (it is persisted for fjall directories):

```rust
db.dql_alter(r#"
    name: string @index(exact, term) .
    age: int @index(int) .
    friend: [uid] @reverse .
    type Person {
        name
        age
        friend
    }
"#)?;
```

```js
db.dqlAlter(`
  name: string @index(exact, term) .
  age: int @index(int) .
  friend: [uid] @reverse .
  type Person {
    name
    age
    friend
  }
`)
```

```python
db.dql_alter("""
name: string @index(exact, term) .
age: int @index(int) .
friend: [uid] @reverse .
type Person {
  name
  age
  friend
}
""")
```

Inspect the active schema and preview changes before applying them:

```rust
let schema = db.dql_schema()?;
let plan = db.dql_schema_plan("name: string @index(exact) .")?;
```

```js
const schema = JSON.parse(db.dqlSchema())
const plan = JSON.parse(db.dqlSchemaPlan('name: string @index(exact) .'))
```

```python
schema = json.loads(db.dql_schema())
plan = json.loads(db.dql_schema_plan("name: string @index(exact) ."))
```

`dql_schema` reports predicates, named types, predicates currently indexing,
and schema generation. The plan reports additions and changes without
applying them; changed or protected definitions require attention. Plan
validation covers DQL syntax and protected built-ins, but does not execute
index rebuilds or predict data-dependent failures. The result is advisory:
`dql_alter` does not enforce a confirmation token, and additive/updating
semantics remain in effect.

`dql_alter` is patch-style: leaving a predicate out never drops it. For
applications that keep one complete schema file as desired state, use the
separate diff/apply flow. First review every omission:

```rust
let desired = "name: string @index(exact) .\ntype Person {\n name\n}";
let diff = db.dql_schema_diff(desired)?;
// diff.dropped_predicates and diff.dropped_types identify omissions.
db.dql_schema_apply_desired(desired, true)?;
```

```js
const desired = 'name: string @index(exact) .\ntype Person {\n name\n}'
const diff = JSON.parse(db.dqlSchemaDiff(desired))
// Review diff.destructive_changes before applying.
db.dqlSchemaApplyDesired(desired, true)
```

```python
desired = "name: string @index(exact) .\ntype Person {\n name\n}"
diff = json.loads(db.dql_schema_diff(desired))
# Review diff["destructive_changes"] before applying.
db.dql_schema_apply_desired(desired, confirm_changes=True)
```

Desired-state mode is explicit; it does not run automatically at open. It
requires confirmation when definitions change or are omitted. Dropping a
predicate deletes its data and indexes; dropping a type removes only the named
type definition and preserves `datastreamdb.type` membership edges. Use
`dql_drop_predicate(name, confirm=true)` or `dql_drop_type(name,
confirm=true)` for a single explicit drop. Predicate drops journal schema
history and remove data in one storage batch. If a desired-state apply fails
after it is journaled, close and reopen the database to replay the operation
before retrying or serving queries.

An empty schema file on a fresh instance remains a no-op over protected
built-ins. Applying an empty desired schema to an existing instance is
destructive: it drops all user predicates and named types, so review the diff
and confirm it first.

For version-controlled changes, apply non-empty DQL schemas as ordered
migrations with sortable IDs:

```rust
let first = db.dql_migrate("001-base", "name: string @index(exact) .", false)?;
let applied = db.dql_migrations()?;
```

```js
const first = JSON.parse(db.dqlMigrate('001-base', 'name: string @index(exact) .', false))
const applied = JSON.parse(db.dqlMigrations())
```

```python
first = json.loads(db.dql_migrate("001-base", "name: string @index(exact) ."))
applied = json.loads(db.dql_migrations())
```

Migration IDs allow only ASCII letters, digits, `.`, `_`, and `-`; each new ID
must sort after the latest applied ID. The SHA-256 checksum covers the exact
schema text. Reapplying the same ID and text is an idempotent no-op; reusing an
ID with different text or applying an earlier ID is rejected. Migration
records are persisted with schema history. Changes to existing definitions
require explicit approval (`confirm_changes=true` in Rust, Node, or C;
`confirm_changes=True` in Python). This does not provide rollback or
transactional index rebuilds: inspect the schema plan first, back up before
changes that rebuild indexes, and treat any failed migration as requiring
operator inspection before retrying.

C uses the envelope:

```json
{"op":"dql_alter","schema":"name: string @index(exact) . friend: [uid] @reverse . type Person { name\nfriend }"}
```

The C-compatible request envelope also supports schema inspection/planning:

```json
{"op":"dql_schema"}
{"op":"dql_schema_plan","schema":"name: string @index(exact) ."}
{"op":"dql_schema_diff","schema":"name: string @index(exact) ."}
{"op":"dql_schema_apply_desired","schema":"name: string @index(exact) .","confirm_changes":true}
{"op":"dql_drop_predicate","predicate":"age","confirm":true}
{"op":"dql_drop_type","type_name":"Person","confirm":true}
{"op":"dql_migrate","id":"001-base","schema":"name: string @index(exact) .","confirm_changes":false}
{"op":"dql_migrations"}
```

### Conditional upserts

Embedded upserts combine a DQL query, an `@if` condition, and one or more
mutation blocks. Scalar JSON variables are bound to the query; UID variables
from query blocks can be used as mutation subjects or objects, and scalar
`val(variable)` values can be copied to the matching UID.

```rust
let upsert = r#"
upsert {
  query find($email: string!) {
    matches(func: eq(email, $email)) { matched as uid }
  }
  mutation @if(eq(len(matched), 0)) {
    set { _:person <email> "ada@example.test" . }
  }
  mutation @if(eq(len(matched), 1)) {
    set { uid(matched) <name> "Ada" . }
  }
}
"#;
let assigned = db.dql_upsert(upsert, &serde_json::json!({
    "email": "ada@example.test",
}))?;
```

Conditions support `eq`, `gt`, `ge`, `lt`, and `le` over integers and
`len(variable)`, combined with `AND`, `OR`, parentheses, and `not(...)`.
Mutation `uid(variable)` references expand UID lists. `val(variable)` uses
the scalar value associated with each mutation subject UID; missing values and
UID-valued variables are rejected. Embedded DQL mutations and upserts are
serialized per instance, but this is not a distributed transaction and does
not serialize writes issued through other processes or standalone server
nodes.

## Query variables

Use scalar JSON variables instead of interpolating user or agent input into
DQL. The query parser binds values as AST parameters; strings, numbers,
booleans, and `null` are accepted, while arrays and objects are rejected.

```rust
let result = db.dql_query_with_variables(
    "query find($name: string!) { q(func: eq(name, $name)) { name } }",
    &serde_json::json!({"name": "Ada"}),
)?;
```

```js
const result = JSON.parse(db.dqlQueryWithVariables(
  'query find($name: string!) { q(func: eq(name, $name)) { name } }',
  JSON.stringify({ name: 'Ada' }),
))
```

```python
result = json.loads(db.dql_query_with_variables(
    "query find($name: string!) { q(func: eq(name, $name)) { name } }",
    json.dumps({"name": "Ada"}),
))
```

## Relationship data

```rust
let assigned = db.dql_mutate(r#"{
    set {
        _:ada <name> "Ada" .
        _:ada <age> "36"^^<xs:int> .
        _:bob <name> "Bob" .
        _:bob <age> "25"^^<xs:int> .
        _:ada <friend> _:bob .
        _:ada <datastreamdb.type> "Person" .
        _:bob <datastreamdb.type> "Person" .
    }
}"#)?;
```

`dql_mutate` returns blank-node assignments (`_:ada -> uid`). GraphQL mutations
use the same engine and do not need a separate DQL mutation.

## Deleting data

Delete blocks take UIDs, so query them first:

```text
{ q(func: eq(name, "Ada")) { uid friend { uid } } }
```

Delete one relationship edge:

```text
{ delete { <0x2> <friend> <0x3> . } }
```

Delete every value of a property:

```text
{ delete { <0x2> <age> * . } }
```

Or delete one exact scalar value:

```text
{ delete { <0x2> <age> "30"^^<xs:int> . } }
```

Pass these to `dql_mutate` / `dqlMutate` / `dql_mutate` like any other
mutation. The reverse edge is removed with the forward edge.

Facets are replaced when the edge is set again; omitted facets are dropped.
Setting the edge with no facet map clears all facets. Deleting the edge removes
its facets. `S * *` removes every outgoing predicate while retaining the UID;
maintained reverse/index/count edges are removed too. See
[deletes](../guides/dql.md#deletes) for the full rules.

## Relationship traversal

```text
{
  people(func: eq(name, "Ada")) {
    name
    age
    friend {
      name
      age
    }
  }
}
```

```js
const result = JSON.parse(db.dqlQuery(`
  { people(func: eq(name, "Ada")) { name friend { name } } }
`))
```

Reverse edges work with `~friend` when the predicate has `@reverse`:

```text
{ q(func: eq(name, "Bob")) { name ~friend { name } } }
```

## Recursive queries

`@recurse` walks a predicate repeatedly. Recursion is query-time only: there is
nothing to declare in the schema, and `@recurse` never appears there. Put every
predicate in one block; nested child blocks are rejected.

```text
{
  chain(func: eq(name, "A")) @recurse(depth: 4) {
    name
    friend
  }
}
```

- `depth` counts levels including the root: `depth: 1` returns only the root,
  `depth: 2` adds direct friends, and so on.
- `loop: false` (the default) deduplicates edges, so a cycle is traversed once
  and expansion stops when no new edge remains.
- `loop: true` allows revisiting edges and requires `depth > 0`. Use it when
  repeated paths in a cyclic graph matter.
- Omit `depth` (or set `0`) with `loop: false` for unbounded expansion. The
  engine stops at the 1,000,000-edge query budget.
- Embedded APIs support scalar DQL query variables through parameter binding,
  including the `depth` and `loop` arguments to `@recurse`. Standalone clients
  can provide variables through the variables header.

The `friend` predicate must be declared as `[uid]` (and `@reverse` if you need
`~friend`).

## Nested pattern filters

```text
{
  q(func: has(name)) @filter(eq(name, "Ada")) {
    name
    friend @filter(gt(age, 20)) {
      name
      age
    }
  }
}
```

This is a pattern query: the root selects candidates, `@filter` constrains the
root, and the nested `friend` block applies a second filter to related nodes.

`@normalize`, `@cascade`, `@ignorereflex`, and `@groupby` are also available.
`@ignorereflex` is a block-level directive: put it on the query block, not on a
predicate. See the [DQL directives](../guides/dql.md#directives) table for the
full list.

Other useful roots and filters:

```text
{ q(func: has(friend)) { name } }
{ q(func: uid(0x2, 0x3)) { name friend { name } } }
{ q(func: eq(age, 36)) @filter(has(friend)) { name } }
{ q(func: has(name), orderasc: name, first: 10) { name } }
```

## Legacy GraphQL compatibility

GraphQL is retained during the transition only. New applications should use
DQL; the Rust core requires opting into its `graphql` feature, while the
current Node and Python bindings retain the old methods for compatibility.
See the [GraphQL migration guide](../guides/graphql.md).

```js
db.setGraphqlSchema(`
  type Post {
    id: ID!
    title: String @search(by: [term])
    numLikes: Int @search
    author: Author @hasInverse(field: posts)
  }
  type Author {
    id: ID!
    name: String @id @search(by: [hash])
    posts: [Post]
  }
`)
```

Mutation and relationship query:

```graphql
mutation {
  addPost(input: [{title: "Hello", numLikes: 42, author: {name: "Ann"}}]) {
    post { id title numLikes author { name } }
    numUids
  }
}
```

```graphql
{
  queryPost(filter: {title: {anyofterms: "Hello"}}) {
    title
    numLikes
    author { name }
  }
}
```

## GraphQL subscriptions

Subscriptions are **poll-based**. The embedded handle captures an initial
response, then returns a changed response when the query result changes:

```js
const id = db.graphqlSubscribe(`
  subscription {
    queryPost(filter: {title: {anyofterms: "Hello"}}) {
      title
      numLikes
    }
  }
`)

let event = JSON.parse(db.graphqlNext(id, 0)) // initial: changed=true
db.graphql('mutation { addPost(input: [{title: "Hello again"}]) { numUids } }')
event = JSON.parse(db.graphqlNext(id, 1000))  // changed=true after the mutation
db.graphqlUnsubscribe(id)
```

`graphqlNext(id, wait_ms)` blocks up to `wait_ms`, polling at the subscription
interval. It returns `{changed, closed, response?}`; `closed` becomes true when
the subscription is cancelled or the GraphQL schema is replaced.

In Rust, use the `Subscription` handle directly:

```rust
let sub = db.graphql_subscribe(query, json!({}), &headers, Duration::from_millis(100))?;
assert!(matches!(sub.next()?, SubscriptionEvent::Changed(_)));
let changed = sub.next_timeout(Duration::from_secs(2))?;
sub.close();
```

## Supported types

The [schema reference](../reference/schema.md) has a declaration and query
example for every type and index tokenizer.

### DQL predicate types

| Type | Meaning | Index tokenizers |
|---|---|---|
| `string` | UTF-8 text | `exact`, `term`, `fulltext`, `trigram`, `hash` |
| `int` | 64-bit signed integer | `int` |
| `float` | 64-bit floating point | `float` |
| `bool` | Boolean | `bool` |
| `datetime` | RFC3339 date/time; use this for calendar dates | `year`, `month`, `day`, `hour` |
| `geo` | GeoJSON geometry: Point, LineString, Polygon, MultiPolygon | `geo` |
| `uid` | Relationship to another node | Not indexable; supports `@reverse` |
| `password` | Hashed password | Not indexable |
| `bigfloat` | Arbitrary-precision decimal | No dedicated index tokenizer |
| `binary` | Raw bytes | Schema-supported; not exposed in GraphQL |
| `float32vector` | Float32 vector | `similar_to`; exact by default, opt-in approximate HNSW |
| `default` | Untyped/auto-derived scalar | Depends on the derived type |

There is **no separate `date` type**: use `datetime` with an RFC3339 value such
as `"2026-11-25T00:00:00Z"`.

### Spatial types

DQL uses `geo` and stores GeoJSON geometries. GraphQL exposes them as:

| GraphQL type | Geometry |
|---|---|
| `Point` | Point |
| `PointList` | Line string / point list |
| `Polygon` | Polygon |
| `MultiPolygon` | Multi-polygon |

### GraphQL type mapping

| GraphQL type | DQL type |
|---|---|
| `ID` | `uid` |
| `String` | `string` |
| `Int` / `Int64` | `int` |
| `Float` | `float` |
| `Boolean` | `bool` |
| `DateTime` | `datetime` |
| `Point`, `PointList`, `Polygon`, `MultiPolygon` | `geo` |
| `[T]` | list predicate |
| Object type | `uid` relationship, usually with `@hasInverse` |

### Other data

| Item | Embedded graph support |
|---|---|
| Relationships | `uid` predicates, lists, `@reverse`, `@hasInverse` in GraphQL SDL |
| DQL values | RDF literals in mutations; JSON output from queries |
| GraphQL values | GraphQL scalar/object/list types from the user SDL |
| Raw KV values | UTF-8 strings in bindings; arbitrary bytes in Rust |
| Binary graph values | Not exposed through the DQL or GraphQL query envelope |

## Errors

- Rust: `Result<_, CoreError>` (`Query`, `Schema`, `Posting`, `GraphQl`).
- Node: thrown `Error`.
- Python: `RuntimeError`.
- C: non-zero status + `datastreamdb_last_error()`.

GraphQL execution errors are returned inside the GraphQL response
(`response.errors`), not as transport errors.

## 0.3.0 boundaries

- Single-node only; no Raft/zero/worker, ACL, or namespaces.
- `dql_alter` is patch-style; desired-state diff/apply and explicit confirmed
  predicate/type drops are available through the embedded APIs. Destructive
  schema changes do not provide rollback or transactional index rebuilds.
- DQL upserts support scalar query variables, count guards, and UID/value
  variables in mutation blocks.
- Schema plans are advisory; migrations are checksummed and ordered but do not
  provide rollback or transactional index rebuilds.
- GraphQL subscriptions are poll-based; no WebSocket transport.
- Embedded GraphQL supports `@auth` (JWT validation plus static and RBAC rule
  evaluation). `@custom` HTTP/lambda resolvers and remote schemas are not
  supported. DQL vector search is available through
  `similar_to`, including exact search and opt-in HNSW.
