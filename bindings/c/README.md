# bindings/c

Reference C consumer of the stable ABI in [`datastreamdb.h`](../../crates/datastreamdb-ffi/datastreamdb.h).
Any language with a C FFI (Go, Zig, Swift, …) follows this same shape.

The ABI takes JSON envelopes. Graph applications should use `dql_alter`,
`dql_mutate`, and `dql_query`; GraphQL operations are deprecated for the 0.3
transition and planned for removal in 0.4. Use `datastreamdb_execute_result`
when the client needs machine-readable operation errors; raw key/value
operations remain available for low-level storage.

Schema is optional for scalar predicates. `dql_alter` is additive/updating;
`dql_schema_diff` and `dql_schema_apply_desired` are explicit full-state
operations. Review the diff before applying: omitted predicates are dropped
with their data and require `"confirm_changes": true`. Single predicate/type
drops use `dql_drop_predicate` and `dql_drop_type` with `"confirm": true`.

Guide: <https://fab679.github.io/datastreamdb/embedding/c/>

## Build and run the smoke test

```sh
cargo build -p datastreamdb-ffi
gcc bindings/c/smoke.c -o /tmp/datastreamdb-c-smoke \
  -I crates/datastreamdb-ffi -L target/debug -ldatastreamdb_ffi -lpthread -ldl -lm
LD_LIBRARY_PATH=$PWD/target/debug /tmp/datastreamdb-c-smoke
```

`smoke.c` opens two isolated instances, runs DQL alter/mutate/query envelopes,
checks that the instances do not share data, and verifies structured error
handling.
