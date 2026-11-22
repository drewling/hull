@AGENTS.md

## Working on Hull

- Use current `origin/main` and the project authorities (`GOAL.md`, `DECISIONS.md`, `docs/RUST.md`, `docs/alpha-audit.md`), not a stale checkout. Recheck an audit item's acceptance before removing it.
- Keep the user's real outcome first: Hull chat, lead, seat, question, answer and continuation. Alpha is done when the audit is exhausted, exact-main CI is green and a clean-install scratch run shows that journey.
- Prefer working changes and deleting superseded code over new machinery, counters or process. Use queue rows and PRs for ownership and evidence; no status or proof files.
- The lead merges coherent PRs when CI is green and the independent review is clear. If main goes red, revert the causally implicated change, not unrelated work.
- Don't lose staged, dirty, untracked or unique work. Coordinate on files that someone else is editing.

## Builds, accounts and evidence

- `/Users/light/.hull-target-dev` is for automatic main Dev builds only. Build in your own worktree-bound `CARGO_TARGET_DIR`; don't clean another lane or reset global caches.
- Sign Hull dev executables, tests and captures with the shared Apple Development identity. Synthetic runs use a unique `HULL_KEYCHAIN_SERVICE_SUFFIX`, scratch `HOME`, `TMPDIR` and `--data-dir`; keep `SHELL`, `CARGO_HOME` and `RUSTUP_HOME`. Developer ID and notarization aren't alpha prerequisites.
- The owner authorizes use of available accounts, dev certificates and permissions for Hull work. Don't expose credentials, account identifiers or OAuth callback URLs.
- UI work: check actual behavior, attach signed captures to the PR, and compare with the approved FigCraft design. FigCraft wins on look and layout.
- After tests or captures, close the Hull instances you launched and remove scratch you no longer need.
- The live FigCraft guest is unsaved and pathless: don't reload, overwrite or save it.

## Product decisions

- Manual answers stay available. An explicitly warned user may ask Hull again even if an earlier attempt may still be running; never claim duplicates are impossible.
- Away triage becomes Ready only after the exact live successful post-tool hook. Ready is independent of presence; recheck Away and the current decision at claim.
- Label persisted delivery/run status as last recorded, not necessarily live.
- The provider-refused #3283 folder-limit work is not retried or routed around.

## Gotchas worth keeping

- Send `rig` messages with a quoted heredoc or body file; backticks in a double-quoted argument run as commands. Address seats exactly (`orch-lead@hull`).
- `cd` into the assigned worktree and check `git rev-parse --show-toplevel` before worktree commands; `CARGO_TARGET_DIR` and `git -C` don't choose the source checkout.
- Use the package name from `Cargo.toml` with `cargo -p` (`hull-store`). `hull-app` is binary-only.
- `gh api` has no `--repo`; use `repos/OWNER/REPO/...`.
- FigCraft: copy node IDs from tool output, `get_node` reads `fills` and `node.set` writes `fill`, check the ancestor chain before calling a layer visible, and use Lucide instances from the design system.
- GPUI tests: scroll with `simulate_event(ScrollWheelEvent)`, measure with `debug_bounds` on a `debug_selector` element, and mutate state through `window.update` while a `VisualTestContext` is live.
- Runtime: when adding a `ToolBackend` variant, update the exhaustive dispatch validator in the same change; check `supported_host_tool_schema` before adding JSON Schema keywords.
- Don't raise a ratchet to hide an avoidable regression.
