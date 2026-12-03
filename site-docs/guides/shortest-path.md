# Shortest path

DQL finds a shortest route between two nodes with a `shortest` root. The root
names the two endpoints and one level of predicates to traverse.

```text
{
  shortest(from: 0x2, to: 0x4) {
    friend
  }
}
```

`from` and `to` take UIDs or `uid(...)` variables. The response contains the
route under `_path_`:

```json
{
  "shortest": [],
  "_path_": [{
    "uid": "0x2",
    "_weight_": 2.0,
    "friend": { "uid": "0x3", "friend": { "uid": "0x4" } }
  }]
}
```

The `_weight_` is the route weight; with no edge weights it counts the edges
traversed.

## Bind the route to a variable

Use an alias and a second block to fetch node properties along the path:

```text
{
  path as shortest(from: 0x2, to: 0x4) {
    friend
  }
  path(func: uid(path)) {
    name
  }
}
```

## Options

| Argument | Meaning |
|---|---|
| `numpaths` | Number of loopless routes to return (k-shortest paths). |
| `depth` | Maximum traversal depth; longer routes are pruned. |
| `minweight` | Minimum route weight to accept. |
| `maxweight` | Maximum route weight to accept. |
| `maxfrontiersize` | Frontier cap per expansion step. |

```text
{
  shortest(from: 0x2, to: 0x4, numpaths: 3, maxweight: 6) {
    friend
  }
}
```

With `numpaths: 2` over an Alice–Bob–Tom–Mallory chain plus a direct
Alice–Mallory edge, `_path_` holds both routes while the path variable holds
only the shortest:

```json
{
  "_path_": [
    { "_weight_": 1.0, "uid": "0x2", "friend": { "uid": "0x5" } },
    { "_weight_": 3.0, "uid": "0x2", "friend": { "uid": "0x3", "friend": { "uid": "0x4", "friend": { "uid": "0x5" } } } }
  ],
  "path": [{ "name": "Alice" }, { "name": "Mallory" }]
}
```

## Constraints

Intermediate nodes can be constrained with `@filter` on the traversed
predicate:

```text
{
  path as shortest(from: 0x2, to: 0x5) {
    friend @filter(not eq(name, "Bob"))
  }
  path(func: uid(path)) {
    name
  }
}
```

!!! note "Edge weights are not working yet"
    Upstream DQL weights edges through `@facets(weight)` in the `shortest`
    block, but that form currently fails with a facets-matrix error. Until it
    is fixed, every edge weighs 1.0 and `_weight_` counts traversed edges.

## Rules

- `from` and `to` are required and must be UIDs or `uid(var)`.
- Put every traversed predicate in the single `shortest` block; `expand()` is
  rejected inside it.
- Only one `shortest` block per query; a second one is a parse error.
- The path variable must be consumed by another block, otherwise the query is
  rejected as defining an unused variable.
- The search stops at the same 1,000,000-edge query budget as `@recurse`.
- `from` and `to` accept literal UIDs or UID variables created by a `var`
  query block. Standalone HTTP requests can also bind query variables with the
  `X-DataStreamDB-Vars` header; see the [HTTP API](http-api.md#query-flags).
- A missing route returns no `_path_` key (with an empty `path`), not an
  error.

The implementation is Dijkstra for one route and a loopless k-shortest-paths
expansion when `numpaths > 1`.
