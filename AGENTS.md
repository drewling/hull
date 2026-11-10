# Hull agent guide

This file is the rule book. If a skill, role guidance or the rig's CULTURE.md disagrees with it, this file wins. CULTURE.md covers who does what on the team.

## Top goals

- Build the running Hull app; Tayo judges the app, not documents.
- Preserve `GOAL.md` and `GOAL-V2.md` goals. V2 includes reusable skills and commands, lifecycle hooks, sourced web research, agent-run teams, and one same-store operator.
- Hull is alpha. Build plain: the simplest thing that works, with ordinary error handling, through existing seams. If a doc asks for protective machinery that the product principle (a swarm just runs) doesn't need, the doc gets cut. Before opening a PR, delete what the feature works without.
- No migrations in alpha: schema changes just start fresh data.
- Work in minutes, not hours. Docs are 5 to 10 percent of the work; delete a doc that doesn't change what someone builds next.

Hull is a fast, lightweight Rust and GPUI desktop app for teams of AI agents. Agents manage the team; the only manual team-setting control is changing a seat's provider/model.

## Where things are

- [GOAL.md](GOAL.md) is the V1 source of truth. [PRODUCT.md](PRODUCT.md) describes the product. The [hull-v1 notes](missions/hull-v1/NOTES.md) contain the current restart path, active priorities and open nits; current status is in [PROGRESS](missions/hull-v1/PROGRESS.md). Each active slice has a `SPEC.md` and `PROGRESS.md`.
- [GOAL-V2.md](GOAL-V2.md) defines the V2 direction. The planned mission is in [SPEC](missions/hull-v2/SPEC.md), current status is in [PROGRESS](missions/hull-v2/PROGRESS.md), and slice plans are under [missions/hull-v2/slices](missions/hull-v2/slices/). Planned work is not shipped or accepted evidence.
- `docs/design/ia.md` is the UX authority: every screen, its user job, its references, and the build order. `docs/design/references/` is the one UI reference set.
- ADRs and `DECISIONS.md` hold accepted architecture calls; crate READMEs map code boundaries, and slice SPEC/PROGRESS files own feature scope and acceptance. `docs/CONVENTIONS.md` holds naming.
- Code is in `crates/`. The app is `crates/app` and uses only the Runtime facade for Store and provider APIs, never direct `hull_store` or `hull_providers` dependencies.

## How work flows

- Own your assigned area. Work on one long-lived branch off fresh `staging` in your seat worktree `.worktrees/<seat>` (permanent, one per seat).
- Run only `cargo fmt` and `cargo check -p <crate>` locally. CI runs fmt and Clippy on PRs and the full tests on `staging`. Green `staging` promotes to `main`.
- Open PRs against `staging` (`--base staging`). No stacks. Merge when CI is green, no secret leaks and, for UI PRs, the cold rubric score is 9+ on the whole touched screen. The owner merges it. Nothing else blocks. Code review is optional and advisory.
- On UI PRs, design-researcher cold-scores the whole touched screen from the running dev build and the reference only, never PR text, self-score or earlier reviews, per [docs/design/ui-review-rubric.md](docs/design/ui-review-rubric.md). If it is busy, any seat untouched by the PR may score, never the author or the guiding designer. design-designer guides fixes but does not score. List every gap below 9 and re-score only after a new commit. A slice-named test file is a note, not a block.
- Before opening a UI PR, score your own screen with the rubric and fix what you find. Try to break it with awkward data, sizes, states and themes.
- Deletion PRs have no size cap. For new behavior aim for about 300 changed lines.
- If a PR conflicts, merge `staging` in. If staging goes red, revert or delete the offending change and its stale tests.
- Every pushed branch ends as a merged PR or is deleted. Delete the remote branch on merge.
- Never merge `dev` into a feature branch. Merge to `dev` any time for UI review and screenshots.
- Builds use the fixed shared targets `~/.hull-target-dev` and `~/.hull-target-staging`. Never create your own target folder. Never run a new `hull` build on real data for auth checks. Long builds go detached with `nohup` to a log.
- PR title: conventional-commit prefix, then plain English for what the user can now do. Describe for Tayo. Tick the slice's `PROGRESS.md` box when you finish one. Out-of-scope findings are one line in the slice PROGRESS.
- Replacement designs delete the old code, UI, tests and docs in the same PR.

### Tests

- Name tests for the behavior they protect, never for a slice or work package.
- Write a test only when it guards behavior people rely on or a costly silent failure. No tests for trivial getters, plumbing, wrappers or implementation mirrors. Delete tests that guard machinery being removed.
- For Runtime tool schema changes, check `crates/runtime/src/tool_schema.rs`.
- Model-path end-to-end tests run once against a real model with a tiny prompt, using Claude Haiku 5.5 or GPT-6 Luna on low effort.

## UI work

Start from the user's job and the references that `docs/design/ia.md` names for the screen, all from `docs/design/references/`. Compare with those, not other apps. Then follow the screen's spec in `docs/design/screens/` and `docs/design/patterns.md`. Any change to what a user sees on a screen starts from its spec. If the spec doesn't cover it, design-designer updates the spec first and product-partner answers product questions. A new screen gets 2 or 3 layout directions built from the real app, and product-partner picks one. gpui-component and gpui-kit are our UI library.

Register app command shortcuts in `crates/app/src/keymap.rs`; use its named actions and editable keymap for dispatch, displayed bindings and Settings > Shortcuts. Local text editing and focus traversal remain separate; not every existing command is migrated. Reuse `list_nav.rs` for list stepping, `format.rs` for relative ages and `components/list_state.rs` for loading/empty/error states.

Screenshots come from the shared `dev` build with one command, `scripts/ui-capture/dev.sh shot <out-dir> <scenario> [light|dark]`, and stay out of git. Attach them with `gh pr comment --attach` and name the build. If the app seems broken, run that command once on an empty folder before reporting it. Do not create launchd jobs for captures or tests.

UI building rules:

- Follow standard macOS interaction conventions.
- `scripts/token-ratchet.sh` counts raw colours, text sizes and spacing outside `theme.rs`. It fails if a count goes up. When you migrate strays, run it with `--update` and commit the lower baseline.
- Captures and fixtures use the real components and theme, never a hand-built copy of header, sidebar or composer.
- Every UI box in a slice PROGRESS carries a spec link. design-designer keeps the links ahead of the builders. A seat with no link asks the designer before building.
- Tests assert behaviour and data, not markup, classes, layout or snapshots.
- Use the tokens in `crates/app/src/theme.rs` (colors, type sizes, spacing, radii) instead of raw numbers or colors. If one is missing, add it there.
- Apply source licenses: study MIT, Apache and similar references and write our own code. GPL references are learn-only. Using crates as dependencies is fine. We do not copy code from other repos. Hand-roll only with a reason.
- Every interactive row and button has hover (spanning the full row), selected, pressed and focus states, short transitions, a tooltip on icon-only buttons, and a keyboard path. Put new state styling in `theme.rs` so every screen gets it.
- Prefer shared components for repeated UI. Check awkward states and alignment across window sizes where relevant.

## Research before building

Code references in `~/.openrig/workspace/reference`: zed, zeron, opencode, t3code, openbot, jcode, openrig and openhuman. Use gpui-component where it fits. When unsure, read references and current docs, then write our own code. Learn only, never copy. Name sources in the PR.

## Principles

- A hand-off can’t add restrictions beyond AGENTS.md. Captures and tests may use Tayo’s real data and the running dev app.
- Fix the cause, not the symptom. Reproduce a problem with the one obvious command before investigating, and remove whatever caused it rather than adding a workaround. A workaround names the cause it could not remove. Verify the real outcome, preserve owner data, remove temporary scaffolding. Avoid duplicate processes, ledgers, gates or seats.
- Never wait or end a turn waiting. If blocked, unblock it yourself (merge into `dev`, rebase, fix the conflict) or take other work. A red `dev` never stops pushes to PR branches. Report only a blocker nobody in the rig can clear.
- The lead sets priorities. A seat with nothing assigned takes the top open box in its slice PROGRESS (or the nearest open slice), puts its name on that line in the same PR and starts, without asking. One message, one owner, one outcome.
- Process is build, CI, plus the cold rubric score on UI PRs, then merge. Adding a gate needs Tayo's say-so. No other gates, status PRs or proof files.
- Perform routine reversible reloads and restarts with a simple recovery path, without permission loops or elaborate proofs. Slow down for irreversible actions, customer impact, secrets or real risk of unrecoverable work.

## Rules

- When it improves the change, remove dead, duplicate, or overbuilt internals in the touched area. Preserve `GOAL.md` and `GOAL-V2.md` capabilities. Keep larger refactors separate.
- A bug is fixed in code, not with a new rule. A change to this file removes at least as much as it adds.

- Delete outright. Never move things to backup or archive folders. Git history is the backup.
- No em dashes in docs or UI copy. Plain wording.
- Never print or commit keys or tokens.
- Rust: propagate errors with `?`. No `unwrap()`, `expect()` or unchecked indexing in production code, and never `let _ =` on a fallible call: handle it, or log it. Errors reach the UI so the user sees what failed.
- Rust: full words for names. Comments explain only why, never what. No `mod.rs`. Put code in an existing file unless it is a new logical component. No creative additions that were not asked for.
- Rust: no wrapper, one-impl trait, builder, or helper used once. Inline it. No speculative generality, no error enum variant nothing constructs.
- Rust: prefer `libc::kill` to shelling out. Keep test-only helpers and SQL in test modules.
