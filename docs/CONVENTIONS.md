# Conventions

These conventions apply to new and touched code. Keep public names stable unless a change intentionally replaces the API. PR CI checks formatting and that the workspace compiles. Every push to `staging` runs full Clippy and tests. See [AGENTS.md](../AGENTS.md) for local workflow and quality requirements.

## Naming

| Surface | Convention | Example |
|---|---|---|
| Crates and Rust | Use existing domain crates; packages use `hull-<domain>`, imports `hull_<domain>`. Rust files and functions use `snake_case`; types use `UpperCamelCase`. | `hull-runtime`, `seat_view.rs`, `DecisionId` |
| UI | Reuse authoritative action, settings and theme registries. Actions use verb names; stable IDs use lowercase dotted namespaces; tokens are semantic roles. | `OpenPalette`, `settings.theme.dark`, `text_muted` |
| Tests | Name observable behavior and product boundaries, not incidents or implementation details. | `duplicate_decision_id_preserves_answered_history` |
| Docs | Use descriptive kebab-case names and preserve established root and slice filenames. | `user-model.md`, `PLAN.md` |
| Changes | Keep one coherent change per branch. Use specific imperative commit and PR titles. | `Preserve decision identity on replay` |

## Definition of done: clean as you go

Each PR removes dead code, stale tests and unused fixtures in the area it touches. Keep tests that prove real product behavior and helpers they still consume. Do not delete crash/restart, effect safety or other acceptance coverage just to reduce a count. Remove replaced paths and update stale names and docs together. If there is nothing obsolete in the touched area, do not invent a deletion quota or widen the PR into a repository rewrite.

Review checks the actual user path and cleanup. Do not add process-only tests or one-off CI checks. State what was run and what remains unverified.

## Decisions and dependencies

Record selected design decisions in specs and plans. Fix problems in the chosen path; do not add fallback clauses or alternate implementations. Keep manifests and lockfile changes together.

Follow [AGENTS.md](../AGENTS.md) for reference-app and dependency guidance. Preserve required licence and NOTICE text for distributed dependencies.

### Voice model attribution

The optional Parakeet TDT 0.6B v3 int8 model is by NVIDIA and licensed under CC BY 4.0. Installed copies include a `NOTICE.txt` attributing the model, linking its source model card, and linking the license. Verify current model terms before redistributing model files.
