# Conventions

These conventions are enforced by review, not a new CI check. They apply to new and touched code. Keep existing public names stable unless the change intentionally replaces that API.

## Naming

| Surface | Convention | Example |
|---|---|---|
| Crates | `hull-<domain>` package, `hull_<domain>` Rust import. Use the existing crate for its responsibility. | `hull-runtime`, `hull_runtime` |
| Modules and Rust files | Short domain nouns in `snake_case`. Split by responsibility, not by ticket or author. | `seat_view.rs`, `workflows/decision.rs` |
| Types and traits | `UpperCamelCase`, domain meaning first. Use `Id`, `Revision`, `Cursor`, `Input`, `Snapshot` and `Receipt` for their actual contracts. | `DecisionId`, `WorkSnapshot` |
| Functions and fields | `snake_case`. Commands are verbs, reads describe the returned value. Boolean names state a condition. | `create_work`, `work_snapshot`, `is_current` |
| UI actions and command IDs | Rust actions use `UpperCamelCase` verbs. Stable registry IDs use lowercase dotted namespaces. Labels are concise sentence-case verbs, separate from IDs. | `OpenPalette`, `settings.theme.dark`, `Use dark` |
| Tests | `snake_case` observable behavior, not incident IDs or implementation trivia. Integration file names describe a product boundary. | `duplicate_decision_id_preserves_answered_history` |
| Branches | `<slice-or-kind>/<short-kebab-purpose>`. One coherent change per branch. | `slice-05/decision-routing`, `docs/conventions` |
| PRs and commits | Imperative, specific outcome. PR bodies include the existing `Plan item: <slice>/<id>` line. No mandatory learned-from section. | `Preserve decision identity on replay` |
| Documentation and assets | Descriptive `kebab-case` files. Preserve established root names and slice `SPEC.md`, `PLAN.md`, `PROGRESS.md`. | `user-model.md`, `voice-input.svg` |
| Theme tokens | Semantic `snake_case` roles in the existing theme, not literal colors or area-specific duplicates. State names qualify the role. | `surface`, `text_muted`, `border_focused` |

One settings registry, action registry and theme remain authoritative. Do not add parallel systems to satisfy naming. Use the accepted designer brief for token values, typography, spacing and icons.

## Definition of done: clean as you go

Each PR removes dead code, stale tests and unused fixtures in the area it touches. Keep tests that prove real product behavior and helpers they still consume. Do not delete crash/restart, effect safety or other acceptance coverage just to reduce a count. Remove replaced paths and update stale names and docs together. If there is nothing obsolete in the touched area, do not invent a deletion quota or widen the PR into a repository rewrite.

Review checks the actual user path, the required existing gates, and this cleanup. Do not add process-only tests or CI checks for one-off incidents. State what was actually run and what remains unverified.

## Decisions and dependencies

Commit to the selected design in specs and plans. Do not attach toolkit escape hatches, timebox-then-drop clauses or backup implementation choices. Fix problems in the chosen path. Typed failure handling, truthful unavailable states and the product's approved provider failover are behavior contracts, not permission to abandon the architecture.

Use the latest stable dependencies. The owner-selected UI family is `gpui-pre` with `gpui-kit` 0.8.0. Use one Rust 1.99 toolchain, currently the repository's 1.99.1 pin. Do not maintain a second 1.88 gate or support promise. Dependency owners integrate manifests and the lockfile together. A policy decision is not evidence that an upgrade has landed or passed native acceptance.

## Inspiration and licence notices

README has one Inspired by list. Before building any UI piece, read how the reference apps in `~/.openrig/workspace/reference` build it: zed, zeron, gpui-component, hummingbird, tty7, arbor, zedis, sonora, waku and runner. Learn structure, spacing, states and edge cases, then write our own code. Do not import or copy the reference apps. The exception is that gpui-component and gpui-kit are our UI library and are normal dependencies. Name the files you learned from in the PR body. Plan items do not require a PROVENANCE update.

Public source can be read regardless of licence. Reference apps are learn-only, so no reference code is copied into Hull. Dependency use must respect the actual licence, and required licence and NOTICE text for distributed dependencies is preserved. Do not create a per-item attribution ledger. Verify by inspection and the existing dependency and licence tooling, not a new CI gate.
