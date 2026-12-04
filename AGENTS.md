# Hull agent rules

Hull is a fast, light Rust + GPUI macOS app for teams of AI agents on one shared harness. `GOAL.md` defines capabilities, `DECISIONS.md` holds binding decisions, `docs/alpha-audit.md` §3 is the remaining-work list, and live FigCraft is the UI spec. Work and ownership live in PRs and the OpenRig queue, not progress files.

## Product and safety

- Hull chat, project leads and seats share one agent loop, tools, store and transcript. Agents manage the team; the only manual team control is provider/model per seat. Preserve accepted capabilities while simplifying.
- No migrations in alpha: move an old schema file aside and tell the user. A crash may lose the in-flight turn only; an interrupted run ends as Interrupted and never resumes itself. A warned user may retry while an earlier attempt may still run; do not claim duplicates are impossible.
- Away triage becomes Ready only after the exact successful post-tool hook; recheck Away and the decision at claim. Label persisted delivery/run status as last recorded. Manual answers remain available.
- Keep secrets out of commits, transcripts and logs. The team may use the user's real accounts, credentials and Keychain without asking. Avoid tight retry loops; retry after any credential change or user action, with no standing refusal block. Tests/captures use scratch data, HOME/TMPDIR and a unique `HULL_KEYCHAIN_SERVICE_SUFFIX`.
- Open agent-supplied URLs and paths on user action without a confirmation prompt. Strip control and bidi characters, allow only HTTP(S) browser links and refuse executables. References are learn-only; GPL openhuman code is look-only. Name sources in the PR.

## Code and UI

Follow `docs/RUST.md` and `docs/architecture.md`. Delete the old path in the same change. No speculative layer, wrapper, trait or option without two real callers; machinery needs a GOAL item and observed failure. Preserve the security and recovery invariants in `docs/RUST.md`.

Build UI from shared FigCraft components and `theme.rs` tokens. Interactive controls need hover, pressed and focus states, keyboard paths and icon-only tooltips. Follow macOS conventions. Use the shared signed Dev build on scratch data for captures; report unobserved behavior, and never gate merges on pictures.

## Tests and delivery

- Tests protect user behavior or costly silent failure, not wiring. Drive Runtime APIs or view actions; no test-only production fields or `*_for_test` methods. Use `hull_runtime::testing::ScriptedProvider` and deterministic waits.
- GPUI tests scroll with `simulate_event`, measure `debug_bounds` on a `debug_selector`, and mutate state through `window.update` with a live `VisualTestContext`. A new Runtime `ToolBackend` variant updates the exhaustive dispatch validator; check `supported_host_tool_schema` before adding JSON Schema keywords.
- Run formatting/whitespace checks before push. Mark a production PR ready only after exact-head `cargo check -p <touched crates> --all-targets`; app/runtime changes also run exact-head Clippy with `-D warnings`. Use the shared target `~/.hull-targets.noindex/shared-check`; machine settings stay outside the repo. Name checks not run.
- Open focused conventional-commit PRs with `## Deleted`. The automatic train verifies exact combined CI before landing. If main goes red, fix forward when small, otherwise revert. Ratchet counts only go down.
- Use worktrees under `~/.openrig/worktrees/`; retire merged branches and finished worktrees. Preserve unique work before cleanup. `scripts/check` lists permitted Markdown paths.

## Check before running

`cd` into the intended worktree and verify `git rev-parse --show-toplevel`; `git -C` and `CARGO_TARGET_DIR` do not select source. Before a focused check, touch changed files with `git diff --name-only --diff-filter=d origin/main...HEAD | xargs touch` and verify the test filter. `cargo -p` takes package names such as `hull-store`; `hull-app` is binary-only. `gh api` takes a full `repos/OWNER/REPO/...` path. FigCraft follows the canonical `figcraft-ui-ux` skill.
