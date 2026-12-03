# site-docs

MkDocs source for the published usage site (GitHub Pages).
`mkdocs.yml` at the repo root points here via `docs_dir`; the
existing `docs/` tree stays as developer notes and is not published.

## Layout

| Path | Contents |
|---|---|
| `index.md` | DQL-first landing page, rendered by `overrides/home.html` |
| `get-started/` | Deployment choice, embedded and standalone quickstarts |
| `concepts/` | How the engine works, instances, schema, relationships, transactions |
| `tutorials/` | End-to-end DQL examples; legacy GraphQL examples are separate |
| `embedding/` | Per-language APIs and the embedded DQL reference |
| `guides/` | DQL, standalone APIs, security, backups, tenancy, operations |
| `reference/` | Schema, crate architecture, limitations, changelog |
| `assets/` | Design tokens, landing styles, logo, favicon, small scripts |

The primary reading path is **Get started → Learn the model → Build with DQL →
Embed or operate → Reference**. GraphQL content is grouped as legacy
compatibility. The landing page uses a custom template and design tokens;
content pages use Material for MkDocs with the same tokens applied.

## Build and check locally

```sh
pip install -r docs-requirements.txt
mkdocs build --strict
mkdocs serve  # preview at http://127.0.0.1:8000
```

Publishing runs in `.github/workflows/docs.yml` on pushes to
`master`: strict build, then `gh-deploy` to the `gh-pages` branch.
In the repository settings, set Pages to deploy from that branch.
