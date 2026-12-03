# datastreamdb-tok

Scalar, text, language, and facet tokenization primitives plus indexing
interfaces.

- Go source: `dgraph-main/tok` (reference clone at repo root; read-only).
- Status: tokenizer registry, scalar/text tokenizers, language data,
  stemming, stopwords, facets, and options are implemented and tested.
  DQL has persistent HNSW search, but the low-level `VectorIndex` factory is
  still a stub and persistent full-text query integration remains unfinished.
  See [TODO.md](TODO.md) and [docs/PROJECT_MAP.md](../../docs/PROJECT_MAP.md).
- Embedding: this crate must stay usable from `datastreamdb-core` inside one process with many isolated instances.

## Layout

- `src/` - implementation (see [src/README.md](src/README.md)).
