# DQL-first, ontology, and vector roadmap

**Status: active implementation roadmap, based on workspace version 0.3.0.**
DQL-first defaults, embedded schema inspection/planning, ordered migrations,
scalar query variables, guarded upserts, server-side parameter binding,
confirmed desired-state schema changes, and opt-in persistent HNSW search are
implemented. GraphQL APIs are deprecated for the 0.3 transition and planned
for removal in 0.4.

## Direction

Make DQL the single supported language for defining schema, querying, and
mutating graph data. Treat an application's ontology as its versioned DQL
schema. Add vector storage and search as a native DQL capability, and make the
same safe, discoverable API available to people, scripts, and agents.

## What exists today

- `datastreamdb-dql` has a mature parser and AST; `datastreamdb-query` executes
  graph reads and mutations. Embedded `Instance` exposes `dql_query`,
  `dql_mutate`, and `dql_alter` to Rust, Node, Python, and C.
- DQL schema supports predicate types, indexes, reverse edges, and named
  `type` definitions. Embedded alters are additive/updating; directory-backed
  instances persist and replay alter history.
- Embedded schema inspection, advisory plans, ordered checksummed migrations,
  scalar query variables, and count-guarded upserts with UID and value-variable
  mutation references are implemented. Type membership is an explicit
  `datastreamdb.type` edge; a DQL type definition is not an OWL class or
  inference rule.
- Upserts support count guards and UID/value-variable references in mutations.
  Value variables resolve against the matching UID from query results.
- DQL vector writes validate a fixed `dimension` on indexed predicates,
  finite values, and non-zero cosine vectors. `similar_to` uses exact scans
  by default and opt-in approximate HNSW search with `ef`. HNSW graph and
  generation sidecars use ordinary postings, are atomically invalidated by
  vector mutations, and round-trip through backup/restore. The separate
  low-level `VectorIndex` factory remains a stub.
- The advisory schema plan checks syntax and protected built-ins, but does not
  execute rebuilds or predict data-dependent failures. Full desired-state
  diff/apply and explicit predicate/type drops are available; destructive
  changes require confirmation and do not provide rollback or transactional
  index rebuilds. Schema remains opt-in, so desired-state diffs only manage
  declared definitions; explicit predicate drops also handle data-only
  predicates.
- GraphQL is disabled by default in `datastreamdb-core`; Node and Python
  explicitly enable it for transition compatibility. It remains documented
  and backed by its own crate and workspace dependencies.
- Tokenizer core (registry, scalar/text tokenizers, language data, stemming,
  and options) is implemented and tested. DQL persistent HNSW is implemented;
  adapting it to the low-level `VectorIndex` factory and persistent full-text
  query integration remain separate unfinished capabilities.

## Embedded limitations mapped to the proposal

The current published embedded boundary is described in
[Limitations (0.3.0)](../site-docs/reference/limitations.md). These are the
specific limits the proposal can address:

| Current embedding limitation | Proposed improvement | Coverage |
|---|---|---|
| Embedded DQL alters are additive/updating; destructive schema work needs an explicit workflow. | Structured schema inspection, advisory patch plans, ordered checksummed migrations, desired-state diffs/applies, and confirmed predicate/type drops are implemented. Schema stays opt-in; explicit predicate drops also cover schemaless data-only predicates. No rollback is promised for destructive changes. | Phase 2, implemented |
| Query variables and conditional upserts were not exposed consistently. | Scalar query variables and count-guarded upserts with UID and value-variable mutation references are implemented in embedded Rust, Node, Python, and C APIs. Standalone HTTP accepts a JSON `X-DataStreamDB-Vars` header and gRPC `RunDQLRequest.vars` binds query variables. | Phase 2, implemented |
| Vector schema syntax existed, but vector mutations failed, HNSW was a stub, and `similar_to` was unsupported. | Exact vector search is the default; positive `ef` opts into approximate persisted HNSW. Mutations invalidate sidecars atomically, indexes rebuild on demand, and backup/restore preserves them. | Phase 3, implemented for DQL |
| GraphQL duplicates the DQL path and remains available through bindings. | Core default feature is DQL-only; APIs are deprecated, with Node/Python preserving transition compatibility. Remove runtime and binding surface in 0.4 while retaining stored graph data and DQL schema. | Phases 1 and 4, partial |
| Binding errors are language-native, which complicates uniform agent/client handling. | Add opt-in stable JSON result/error envelopes with typed codes; keep idiomatic direct-method errors as wrappers. | Phase 2, implemented |
| The `tenant` configuration field is only a label, not authorization or isolation. | Document this prominently in agent examples; use separate instances/directories or standalone ACL/namespaces when isolation is required. | Phase 1; documentation and examples only |
| DQL type declarations can be confused with formal ontology reasoning. | Define the first ontology feature set as DQL schema metadata; explicitly exclude OWL/RDFS reasoning and inference. | Product-scope decision |

The proposal does **not** make every embedded limitation disappear:

| Limitation not covered by this proposal | Recommended follow-up |
|---|---|
| Embedded graph mode is single-node, without Raft, ACL, or namespaces. | Keep this explicit in product positioning. If embedded clustering or per-tenant authorization becomes a requirement, scope it as a separate architecture/security milestone rather than treating the `tenant` label as a substitute. |
| No transaction handle spans multiple embedded calls; each mutation commits synchronously. | Preserve the simple one-mutation-is-one-atomic-write behavior for now. Add a transaction/session API only if real application workflows require atomic multi-call operations. |
| `S * *` previously did not delete the subject's outgoing predicates. Facets have no dedicated per-key delete syntax. | `S * *` now expands to per-predicate deletes and updates reverse/index/count edges. No upstream per-key facet-delete syntax was found; retain replacement semantics (resend kept facets, omit removed keys) and avoid a nonstandard syntax until there is a concrete need. |
| The low-level key/value `scan` API has no continuation cursor. | Add cursor pagination only if large key/value scans are a supported user workflow; this is separate from DQL graph pagination. |
| WebSocket subscriptions, embedded ACL, and advanced server/admin functions are absent. | Keep server-specific transport/security/admin work separate from the DQL-first embedded API unless the product requires those capabilities in-process. |

The phase labels above distinguish completed increments from remaining work.
Schema migration support must not silently delete graph data, and vector
support must not be advertised as HNSW until its index lifecycle and query
contract pass the Phase 3 exit criteria. Exact vector search is available, with
its O(N) trade-off documented.

## Recommended decisions

1. **Define “ontology” narrowly for the first release.** It means the
   application's predicates, value types, indexes, relationships, and named
   DQL types. It does not imply OWL/RDFS reasoning, inferred relationships, or
   importing arbitrary ontology formats. Keep DQL schema as the canonical
   representation; do not introduce a second ontology DSL.
2. **Deprecate GraphQL before removing it.** Keep DQL as the quickstart/default
   path, deprecate GraphQL APIs, and stop adding GraphQL-only features in 0.3.
   Keep the implementation behind an opt-in feature for that transition
   release. Remove the crate, workspace wiring, binding methods, and
   GraphQL-only dependencies in the breaking 0.4 release. Publish DQL
   migration examples before removal.
3. **Keep data compatibility separate from API compatibility.** Before
   removing GraphQL, test opening an existing GraphQL-created database with a
   DQL-only build: preserve graph data and the DQL schema derived from SDL.
   Treat any stored original SDL as obsolete metadata; do not delete graph
   predicates or user data as part of GraphQL retirement.
4. **Use migrations for ontology changes.** A checked-in DQL schema file is
   the desired state. Add a schema inspection/diff/validation path and
   versioned, checksummed migrations. Additive changes can apply normally;
   type changes, index rebuilds, and drops must be explicit, report their
   impact, and require confirmation. Do not promise automatic rollback for
   destructive changes.
5. **Make vector dimensions and query results explicit.** Require a fixed
   dimension per indexed predicate, reject mismatched, non-finite, or malformed
   vectors, and support cosine, dot-product, and Euclidean distance with
   documented ordering/threshold semantics. Add a declared dimension option
   to the HNSW schema only after parser, proto, persistence, and migration
   compatibility are agreed. Keep the existing `similar_to` parser shape;
   document its exact positional/named arguments and return distance as part
   of the result contract before exposing it as supported.
6. **Keep one client story.** The same DQL/schema behavior should work through
   core, Node, Python, C, and standalone HTTP. Provide parameter binding rather
   than requiring applications or agents to interpolate values into DQL text.
   Agent-facing examples should be read-only by default, show explicit write
   permissions, and make clear that an embedded `tenant` label is not an
   isolation or authorization boundary.

## Delivery order

### Phase 1 — DQL-first transition

- Add DQL-only examples as the canonical quickstart across Rust, TypeScript,
  Python, C, and HTTP.
- Add `@deprecated`/release notes to GraphQL APIs; disable GraphQL in default
  feature sets while keeping an explicit temporary opt-in.
- Remove GraphQL from the landing-page positioning and mark GraphQL tutorials
  as migration material.
- Add compatibility tests for existing data directories and define the final
  removal release.

**Exit:** a new user can create a schema, write, query, and understand errors
using DQL only; the transitional GraphQL feature is opt-in and clearly marked.

### Phase 2 — Ontology lifecycle and safe DQL use

- [x] Expose structured schema inspection from embedded `Instance` APIs and
  the C request envelope, covering predicates, types, indexes, and index-build
  state.
- [x] Add an advisory schema patch plan with syntax/protected-definition
  validation; it does not simulate index rebuilds or enforce confirmation.
- [x] Add full desired-state schema diffs and explicit, confirmed predicate/type
  drops; keep `dql_alter` patch-style and preserve schemaless defaults.
- [x] Add a migration runner with ordered IDs/checksums and an applied-version
  record; keep DQL text as the migration payload and source of truth.
- [x] Implement scalar embedded query variables and conditional upserts in
  Rust, Node, Python, and the C request envelope.
- [x] Expose parameterized query variables through standalone HTTP and gRPC
  APIs.
- [x] Expand upsert mutation support to value variables associated with query
  result UIDs.
- [x] Define stable machine-readable result/error envelopes and publish compact
  recipes for create-schema, ingest, query, upsert, and pagination.

**Exit:** embedded and standalone clients can safely bind scalar query values
without string construction; schema and data errors are distinguishable and
actionable.

### Phase 3 — Real vector capability

- [x] Lock the exact-search contract: declared dimensions 1–65,536, finite
  float32 values, cosine/dot-product/Euclidean metrics, deterministic
  distance-then-UID ordering, top-k limit 1,000, inclusive maximum-distance
  threshold, and distances included in results.
- [x] Implement vector value encoding and mutation validation. Exact search
  reads persisted postings directly; positive `ef` opts into persistent HNSW.
- [x] Persist HNSW graph and generation sidecars; atomically invalidate on
  updates/deletes, rebuild on demand, and include sidecars in backup/restore.
- [x] Connect `similar_to` to exact search; validate filters, malformed inputs,
  thresholds, and dimension mismatches.
- [x] Test HNSW serialization, exact-oracle ordering on representative vectors,
  reopen, mutation invalidation, and backup/restore.
- [ ] Benchmark realistic dimensions, recall, and update rates before
  recommending production `ef`/`maxElements` defaults.

**Exit:** exact vector writes/search remain available; HNSW is opt-in and
approximate, persistent, invalidated/rebuilt on mutations, and covered by
backup/restore tests. Realistic benchmark/recall characterization remains open.

### Phase 4 — DQL-only release cleanup

- Remove GraphQL endpoints, binding methods, tests, tutorials, feature flags,
  crate wiring, and `async-graphql` dependencies; retain a DQL migration page.
- Update `README.md`, `ARCHITECTURE.md`, `docs/EMBEDDING.md`, `PROJECT_MAP.md`,
  site navigation, limitations, and changelog together.
- Verify that old data opens without GraphQL and that no GraphQL-derived
  schema or user data is lost.

## Open details and recommended answers

| Ambiguity / missing contract | Recommended answer |
|---|---|
| Does “ontology” mean DQL schema or formal reasoning? | First release: DQL predicates/types/indexes only; explicitly exclude OWL/RDFS inference. |
| Is schema introspection available to clients? | Add structured inspection and diff APIs; do not make users parse internal alter history. |
| How are schema changes rolled out? | Versioned DQL migrations; additive by default; destructive changes require dry-run and explicit confirmation. |
| Can queries safely accept agent/user input? | Use DQL variables through embedded typed APIs, the standalone HTTP `X-DataStreamDB-Vars` JSON header, or gRPC `RunDQLRequest.vars`; never interpolate untrusted values. |
| What does vector score mean, and what dimensions are valid? | Fixed schema-declared dimension; reject NaN/infinity; document metric-specific score and ordering. |
| Which vector engine and persistence guarantees? | Implement behind `VectorIndex`, benchmark choices, and require reopen/backup/restore correctness before support claims. |
| When does GraphQL disappear? | One opt-in deprecation release, then a clearly announced breaking removal; migrate data compatibility independently. |
| What can an embedded “tenant” protect? | Nothing by itself; it is a label. Use separate instances/directories or standalone ACL/namespaces for actual isolation. |

## Immediate work

1. Benchmark realistic vector dimensions, recall, and update rates before
   recommending production `ef`/`maxElements` defaults.
2. Before 0.4, test that DQL-only builds open existing GraphQL-created
   databases without losing graph data or DQL schema, then remove the
   deprecated GraphQL surface in the breaking release.

See [PROJECT_MAP](PROJECT_MAP.md), [EMBEDDING](EMBEDDING.md), and the published
[DQL guide](../site-docs/guides/dql.md) for the current implementation.
