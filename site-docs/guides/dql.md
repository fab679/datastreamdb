# DQL guide

DQL is DataStreamDB's language for schema, graph queries, and mutations.
Examples on this page call a standalone server over
[HTTP](http-api.md): schema uses `POST /alter`, reads use `POST /query`, and
writes use `POST /mutate`. The same graph model is available through the
[embedded API](../embedding/queries.md) when you do not need a server.
This guide covers common workflows; the
[schema reference](../reference/schema.md) lists supported types and indexes.

## Schema

```sh
curl -XPOST localhost:8080/alter -d '
name: string @index(exact, trigram) .
age: int .
friend: [uid] .
datastreamdb.type: [string] @index(exact) .
'
```

Types group predicates for `@filter(type(...))`:

```sh
curl -XPOST localhost:8080/alter -d '
type Person {
  name
  age
  friend
}'
```

(Type fields go one per line.)

## Mutations (RDF)

```sh
curl -XPOST 'localhost:8080/mutate?commitNow=true' \
  -H 'content-type: application/rdf' -d '
_:ada <name> "Ada" .
_:ada <age> "36"^^<xs:int> .
_:ada <datastreamdb.type> "Person" .
_:ada <friend> _:grace .
_:grace <name> "Grace" .
_:grace <datastreamdb.type> "Person" .
'
```

Blanks (`_:ada`) come back mapped to uids in `data.uids`. Without
`commitNow`, commit later with the returned `start_ts`:

```sh
curl 'localhost:8080/commit?startTs=123'
```

## Mutations (JSON)

```sh
curl -XPOST 'localhost:8080/mutate?commitNow=true' \
  -H 'content-type: application/json' -d '
{"uid": "_:alan", "name": "Alan", "age": 41, "datastreamdb.type": "Person"}'
```

## Queries

```sh
curl -XPOST localhost:8080/query -d '{
  ada(func: eq(name, "Ada")) {
    uid name age
    friend { uid name }
  }
}'
```

Every root function the engine accepts, with the index it needs (see the
[DQL function reference](../reference/functions.md) for per-function syntax
and tested examples):

| Family | Functions | Index required | Notes |
|---|---|---|---|
| Identity | `uid(...)`, `has(pred)`, `type(Name)` | none | `type()` matches `datastreamdb.type` edges |
| Comparison | `eq`, `le`, `ge`, `gt`, `lt`, `between` | `exact`/`int`/`float`/`bool`/`datetime` (`hash`/`sha256` also serve `eq`) | See [index examples](../reference/schema.md#index-examples) |
| Term | `allofterms`, `anyofterms` | `term` | `allof` intersects, `anyof` unions |
| Full-text | `alloftext`, `anyoftext` | `fulltext` | Stemming/stop words applied |
| Fuzzy | `match(pred, "text", distance)` | `trigram` | Levenshtein match, e.g. `match(name, "Ada Lovelace", 4)` |
| Substring | `regexp(pred, /re/)` | `trigram` | Optional `i` flag for case-insensitive |
| N-gram | `ngram(pred, ...)` | `ngram` | Query without one fails with `not indexed with type ngram` |
| Custom | `allof`/`anyof(pred, tokenizer, query)` | custom tokenizer index | Plugin tokenizers only; built-ins are rejected |
| Vector | `similar_to` | `hnsw(...)` declaration (dimension + metric) | Exact scan by default; positive `ef` opts into approximate HNSW. See [vector search](#vector-search) |
| Geo | `near`, `within`, `contains`, `intersects` | `geo` | GeoJSON predicates |

Two functions live outside root position: `uid_in` is accepted only inside
`@filter` (it is rejected at root), and `checkpwd` is a nested field check for
`password` predicates. Filters, facets, pagination (`first:`/`offset:`),
ordering (`orderasc:`/`orderdesc:`), and `@cascade` follow upstream semantics.

### Vector search

Declare a fixed dimension on an indexed vector predicate:

```text
embedding: float32vector @index(hnsw(metric:"cosine", dimension:"768")) .
```

Write vectors as float arrays. Start with exact search:

```text
{
  nearest(func: similar_to(embedding, 10, "[0.1,0.2,...]")) {
    uid name
  }
}
```

Results include `distance`, ordered ascending by distance then UID. Metrics are
`cosine` (`1 - cosine_similarity`), `dotproduct` (negative dot product), and
`euclidean`. The maximum result count is 1,000. By default, search scans
persisted vector postings exactly (O(N)); optionally set an inclusive maximum
distance with `distance_threshold`.

To opt into approximate HNSW search, add a positive `ef`:

```text
{
  nearest(func: similar_to(embedding, 10, "[0.1,0.2,...]", ef: 64)) {
    uid name
  }
}
```

HNSW indexes persist with the postings and rebuild after vector mutations.
Since DQL filters run after approximate candidate retrieval, they may reduce
the result count; omit `ef` when exact filtered results are required. See
[vector schema details](../reference/schema.md#vector).

## Directives

All six DQL directives are implemented in both standalone and embedded mode:

| Directive | Support | Notes |
|---|---|---|
| `@filter` | Yes | Functions and boolean operators; nested filters. |
| `@normalize` | Yes | Flattens the response to aliased predicates. |
| `@cascade` | Yes | Bare or `@cascade(pred, ...)`; checks nested paths. |
| `@recurse` | Yes | `depth` and `loop`; one level of predicates. |
| `@ignorereflex` | Yes | Block-level; removes a node that is its own ancestor. |
| `@groupby` | Yes | `count`, `min`, `max`, `sum`, `avg`; aliases. |

```text
{ q(func: has(name)) @cascade { name age } }
{ q(func: eq(name, "A")) @ignorereflex { name friend { name } } }
{ q(func: has(age)) @groupby(age) { count(uid) } }
```

`@ignorereflex` applies to the query block. Putting it on a predicate
(`friend @ignorereflex`) is rejected. Recursive traversal uses
`@recurse(depth: N, loop: false)` with every predicate in one block; `depth`
includes the root, and `loop: true` allows cycles and requires a positive depth.
See [recursive queries](../embedding/queries.md#recursive-queries) for the edge
budget and variable rules.

Variables cross blocks with `var()`:

```
{
  var(func: has(age)) { a as age }
  old(func: gt(age, 30)) @filter(uid(a)) { name }
}
```

## Upserts

`cond` guards a mutation on the request's query vars
(`eq/gt/lt/ge/le(len(v), n)`, `AND`-joined). It shines over gRPC,
where one `Request` carries both `query` and `mutations`: the query
runs first, its `var()` counts feed the guard, and failing
mutations are skipped without writing.

Note: `POST /mutate` carries no query, so every `len(v)` reads `0`
there — `@if(eq(len(v),0))` always passes and `@if(gt(len(v),0))`
always fails over plain HTTP. Real upserts need the gRPC
query+mutations form.

## Deletes

Deletes ride in `delete` blocks (bare bodies are always sets):

```sh
curl -XPOST 'localhost:8080/mutate?commitNow=true' \
  -H 'content-type: application/rdf' -d '{
    delete { <0x2> <age> * . }
  }'
```

The delete block takes UIDs or blank nodes, not query functions. Find the UIDs
first:

```text
{ q(func: eq(name, "Ada")) { uid friend { uid } } }
```

### Delete one relationship

Delete the specific edge by naming both endpoints:

```text
{
  delete {
    <0x2> <friend> <0x3> .
  }
}
```

The reverse edge (`~friend`) is removed with it. Deleting one item from a list
predicate removes only that edge.

### Delete all values of a predicate

`S P *` removes every value of that predicate on the node, including its index
entries:

```text
{
  delete {
    <0x2> <age> * .
  }
}
```

For a scalar, naming the exact value also works:

```text
{
  delete {
    <0x2> <age> "30"^^<xs:int> .
  }
}
```

For a language-tagged value, include the tag: `<0x2> <name@es> * .`.

### Delete every predicate on a node

`S * *` deletes every outgoing predicate for the subject, including reverse
edges and index/count entries maintained by those edges. The UID remains
usable but has no outgoing data.

```text
{ delete { <0x2> * * . } }
```

There is no node-delete operation. Removing all of a node's predicates leaves
an empty node; the UID is not reused.

### Facets

There is no dedicated syntax to delete one facet key. Facets on an edge are
replaced when that same edge is set again, so resend only the facet keys you
want to keep; setting the edge without facets clears all facets but preserves
the edge and its reverse:

```text
{
  set {
    <0x2> <friend> <0x3> (role="Trinity", billing=2) .
  }
}
```

Remove just `billing` while keeping the relationship and `role`:

```text
{
  set {
    <0x2> <friend> <0x3> (role="Trinity") .
  }
}
```

Omitted facets are removed. To clear every facet but keep the relationship, set
the same edge without a facet map:

```text
{
  set {
    <0x2> <friend> <0x3> .
  }
}
```

Deleting the edge removes the relationship and its facets. This replacement
behavior is the supported workaround; there is no per-key delete operation
that changes facets in place.

Drop a whole predicate, with all its data, via alter instead:

```sh
curl -XPOST localhost:8080/alter -d '{"drop_attr": "age"}'
```

`{"drop_all": true}` wipes everything (guardians only under ACL).
