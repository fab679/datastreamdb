# DQL function reference

Every query function the engine accepts, with the index it needs and a tested
example. All examples below run against this seed:

```text
name: string @index(exact, term, fulltext, trigram) .
age: int @index(int) .
secret: password .
code: string @index(ngram) .
location: geo @index(geo) .
area: geo @index(geo) .
embedding: float32vector @index(hnsw(metric:"cosine", dimension:"2")) .
friend: [uid] @reverse .
```

```text
{
  set {
    _:a <name> "Ada Lovelace" .
    _:a <age> "36"^^<xs:int> .
    _:a <secret> "hunter2" .
    _:a <code> "graphdb01" .
    _:a <location> "{\"type\":\"Point\",\"coordinates\":[-122.4194,37.7749]}"^^<geo:geojson> .
    _:a <embedding> "[1.0,0.0]" .
    _:a <datastreamdb.type> "Person" .
    _:b <name> "Grace Hopper" .
    _:b <age> "85"^^<xs:int> .
    _:b <embedding> "[0.0,1.0]" .
    _:b <datastreamdb.type> "Person" .
    _:a <friend> _:b .
    _:z <name> "Zone" .
    _:z <area> "{\"type\":\"Polygon\",\"coordinates\":[[[-122.43,37.76],[-122.41,37.76],[-122.41,37.79],[-122.43,37.76]]]}"^^<geo:geojson> .
  }
}
```

Ada is `0x2`, Grace is `0x3`.

## Same query, every client

The examples below show DQL. The same query runs unchanged through every
client; only the call shape differs:

=== "DQL"

    ```text
    { people(func: eq(name, "Ada")) { name friend { name } } }
    ```

=== "curl"

    ```sh
    curl -XPOST localhost:8080/query \
      -d '{ people(func: eq(name, "Ada")) { name friend { name } } }'
    ```

=== "Rust"

    ```rust
    let people = db.dql_query(
        r#"{ people(func: eq(name, "Ada")) { name friend { name } } }"#,
    )?;
    ```

=== "TypeScript"

    ```js
    const result = db.dqlQuery(
      '{ people(func: eq(name, "Ada")) { name friend { name } } }'
    )
    ```

=== "Python"

    ```python
    result = db.dql_query(
        '{ people(func: eq(name, "Ada")) { name friend { name } } }'
    )
    ```

=== "C"

    ```c
    const char *req =
      "{\"op\":\"dql_query\","
      "\"query\":\"{ people(func: eq(name, \\\"Ada\\\")) { name friend { name } } }\"}";
    rc = datastreamdb_execute(h, (const uint8_t *)req, strlen(req), &out, &len);
    ```

## eq

**Syntax:** `eq(pred, value)`.
**Index:** `exact` (strings), `int`/`float`/`bool`/`datetime` (scalars);
`hash`/`sha256` also serve equality.

```text
{ q(func: eq(name, "Ada Lovelace")) { name } }
```

Returns Ada. Works at root and in `@filter`.

## le, ge, gt, lt

**Syntax:** `gt(pred, value)` (and `le`, `ge`, `lt`).
**Index:** the scalar index (`int`, `float`, `datetime`).

```text
{ q(func: type(Person)) @filter(gt(age, 40)) { name } }
```

Returns Grace. Comparison roots such as `gt(year, 2000)` take the same index;
see the [movie walkthrough](../get-started/walkthrough.md#3-query-it) for a
live run.

## between

**Syntax:** `between(pred, low, high)` (inclusive).
**Index:** the scalar index.

```text
{ q(func: between(age, 30, 40)) { name } }
```

Returns Ada.

## has

**Syntax:** `has(pred)`. **Index:** none.

```text
{ q(func: has(age)) { name } }
```

Returns nodes with any `age` edge.

## uid

**Syntax:** `uid(0x2, 0x3)` or `uid(var)`. **Index:** none.

```text
{ q(func: uid(0x2, 0x3)) { name } }
```

Returns Ada and Grace.

## type

**Syntax:** `type(Name)`. **Index:** none (reads `datastreamdb.type` edges).

```text
{ q(func: type(Person)) { name } }
```

Returns Ada and Grace.

## allofterms, anyofterms

**Syntax:** `allofterms(pred, "words...")`.
**Index:** `term`. `allof` intersects (every word), `anyof` unions (any word).

```text
{ q(func: allofterms(name, "Ada Lovelace")) { name } }
```

Returns Ada.

## alloftext, anyoftext

**Syntax:** `anyoftext(pred, "words...")`.
**Index:** `fulltext` (stemming and stop words applied).

```text
{ q(func: anyoftext(name, "Hopper Newton")) { name } }
```

Returns Grace.

## regexp

**Syntax:** `regexp(pred, /pattern/)` or `regexp(pred, /pattern/i)`.
**Index:** `trigram`. Only the `i` modifier is accepted.

```text
{ q(func: regexp(name, /Lovelace/)) { name } }
```

Returns Ada.

## match

**Syntax:** `match(pred, "text", distance)`.
**Index:** `trigram`. Fuzzy Levenshtein match within `distance`.

```text
{ q(func: match(name, "Ada Lovelace", 4)) { name } }
```

Returns Ada.

## ngram

**Syntax:** `ngram(pred, "text")`.
**Index:** `ngram` (without it the query fails with
`not indexed with type ngram`).

```text
{ q(func: ngram(code, "graphdb01")) { name } }
```

Returns Ada.

## near, within, intersects, contains

**Syntax:** `near(pred, [lon, lat], radiusMeters)`,
`within(pred, polygon)`, `intersects(pred, polygon)`,
`contains(pred, [lon, lat])`.
**Index:** `geo`.

```text
{ q(func: near(location, [-122.4194, 37.7749], 1000)) { name } }
{ q(func: within(location, [[[-122.43,37.76],[-122.41,37.76],[-122.41,37.79],[-122.43,37.76]]])) { name } }
{ q(func: intersects(location, [[[-122.43,37.76],[-122.41,37.76],[-122.41,37.79],[-122.43,37.76]]])) { name } }
{ q(func: contains(area, [-122.42, 37.77])) { name } }
```

The first three return the San Francisco node; `contains` matches stored
polygons containing the point (Zone). Points never contain a point.

## similar_to

**Syntax:** `similar_to(pred, topK, "[vector]")`, optionally with `ef: N`
and/or `distance_threshold: D`.
**Index:** the `hnsw(...)` declaration is required (dimension + metric);
without it the query fails. Omitting `ef` scans exactly; a positive `ef`
opts into approximate HNSW.

```text
{ q(func: similar_to(embedding, 2, "[1.0,0.0]")) { name } }
```

Returns Ada (`distance` 0.0) then Grace (`distance` 1.0). See
[vector search](../guides/dql.md#vector-search).

## anyof, allof (custom tokenizers)

**Syntax:** `anyof(pred, tokenizer, "query")`.
**Index:** a custom tokenizer index; built-in tokenizer names are rejected
with `not indexed with custom tokenizer`.

These are the plugin-tokenizer entry points: `anyof` unions the tokenizer's
hits, `allof` intersects them. There is no built-in tokenizer to demo with,
so no runnable example ships here.

## uid_in

**Position:** `@filter` only — rejected at root with
`uid_in function not allowed at root`.

```text
{ q(func: has(name)) @filter(uid_in(friend, 0x3)) { name } }
```

Returns Ada (Grace is `0x3` and Ada's `friend` points at her).

## checkpwd

**Position:** nested field check for `password` predicates, not a root.

```text
{ q(func: eq(name, "Ada Lovelace")) { checkpwd(secret, "hunter2") } }
```

Returns `{"checkpwd(secret)": true}`.
