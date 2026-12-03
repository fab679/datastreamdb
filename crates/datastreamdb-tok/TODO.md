# TODO - datastreamdb-tok

Port status for `tok`. The scalar/text tokenizer and language foundations are
implemented; these remaining items are index/query integration work, not
missing tokenizer scaffolding.

- [x] Tokenizer registry, scalar/date/geo/string tokenizers, and token-ID
  encoding with Go-compatible tests.
- [x] Language tags, collation, stemming, stopwords, and analyzer support.
- [x] Facet encoding and index factory/options interfaces.
- [x] Tantivy-backed in-memory full-text index surface.
- [ ] Integrate full-text index persistence and updates with posting/query.
- [ ] Replace the low-level HNSW `VectorIndex` factory stub with an adapter to
  the persistent query index; DQL already has its own HNSW lifecycle.
- [ ] Verify remaining Go parity and `cargo clippy -p datastreamdb-tok
  --all-targets -- -D warnings` after integration.
