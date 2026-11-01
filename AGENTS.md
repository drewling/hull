# Hull agent guide

## Top goals

- Build the running Hull app; Tayo judges the app, not documents.
- Preserve `GOAL.md` and `GOAL-V2.md` goals. V2 includes reusable skills and commands, lifecycle hooks, sourced web research, agent-run teams, and one same-store operator.
- Protect correctness on send, persistence, and data-loss paths.
- Prefer existing seams; add no machinery without a concrete need.
- Work in minutes, not hours; keep independent work moving.
- Keep docs to 5 to 10 percent of the work and write only what changes what someone builds next.

Hull is a fast, lightweight Rust and GPUI desktop app for teams of AI agents. Agents manage the team; the only manual team-setting control is changing a seat's provider/model.

## Where things are

- [GOAL.md](GOAL.md) is the V1 source of truth. [PRODUCT.md](PRODUCT.md) describes the product. The [hull-v1 notes](missions/hull-v1/NOTES.md) contain the slice order and Slice 13 context; current status is in [PROGRESS](missions/hull-v1/PROGRESS.md). Each original slice has a `SPEC.md` and `PROGRESS.md`.
- [GOAL-V2.md](GOAL-V2.md) defines the V2 direction. The planned mission is in [SPEC](missions/hull-v2/SPEC.md), current status is in [PROGRESS](missions/hull-v2/PROGRESS.md), and slice plans are under [missions/hull-v2/slices](missions/hull-v2/slices/). Planned work is not shipped or accepted evidence.
- `docs/design/ia.md` is the UX authority: every screen, its user job, its reference pattern, and the build order.
- `docs/architecture/` holds the runtime contracts. `DECISIONS.md` holds calls made for Tayo. `docs/CONVENTIONS.md` holds naming.
- Code is in `crates/`. The app is `crates/app` and uses only the Runtime facade for Store and provider APIs, never direct `hull_store` or `hull_providers` dependencies.

## How work flows

1. Own throughput, progress, and quality for the assigned outcome. Take the next step from the slice `PROGRESS.md`; keep independent work moving when blocked.
2. Work in your own `.worktrees/<seat>` worktree. Your seat worktree is permanent.
3. Merge feature branches into shared `dev` at any time without review or a gate. Use its continuous build for UI review and screenshots. If `dev` gets messy, reset it to `staging`; this is the only allowed force-push.
4. Open PRs against `staging`, not `main`. Each PR needs one reviewer OK. UI changes include proof from the shared `dev` build. Merge compatible and dependent PRs in batches.
5. Run tests and strict Clippy once per staging head. Advance `main` only by fast-forwarding a green staging commit. Staging PRs use merge commits or rebase, never squash.
6. Every pushed branch ends as a merged PR or is deleted. If you push a branch without a PR, delete it when done. Never push review checkouts. Delete finished local branches too.

`rig queue create` persists a work item and sends a destination nudge by default unless `--no-nudge` is used. `rig queue undelivered` lists pending items whose create-path nudge failed. A successful create-time nudge does not prove the work was claimed or read, and does not establish continuous polling. Verify ownership and progress from queue state.

Keep a small ready queue for each role where useful work exists. When a seat claims its last ready item, notify the lead to refill it. Do not wait for a periodic backstop.

`rig queue handoff` is for real transfers of work to a successor, including research handed to an implementation owner. Verify the returned successor receipt and check its queue state for a claim. Report pending delivery honestly without creating an approval gate. Use `rig queue create` for unrelated follow-ons, and never invent a successor relationship.

### Worktrees

- One worktree per seat, named for the seat. Never create others (no per-slice, per-task, scratch or /tmp ones).
- Your own seat folder is permanent. Never remove it, even after a merge. Only remove extra folders you made beyond it, and only when they hold no uncommitted work.
- After a merge, delete the merged remote branch and switch to a new branch inside your seat folder.
- Never delete another seat's folder or anything with uncommitted work.

### Building

- `dev` and `staging` use separate `CARGO_TARGET_DIR`s (for example, `~/.hull-target-dev` and `~/.hull-target-staging`) and may build in parallel. Do not build a separate app per PR; use the shared `dev` build for UI review and screenshots.
- Run tests and strict Clippy once on each staging head, not per PR. If a change breaks staging, revert or drop it from staging, then validate the new head.
- Native launches and the shared dev build use the normal Hull data directory, so sign-ins and keys persist. There is no real user data to protect yet, so a scratch `--data-dir` is optional, for tests that need a clean state. Revisit this rule when Hull leaves alpha. Preserve scratch native data; close your own proof apps when capture finishes.
- On macOS, the workspace compiler wrapper signs `hull` and `hull-app` after every link with a valid Apple Development identity (`com.hull.desktop.dev`, `com.hull.desktop.app`), so Keychain approval survives rebuilds. `HULL_DEV_SIGN_IDENTITY` selects a certificate fingerprint. Without an identity, builds still succeed. Changing the wrapper forces a one-time workspace rebuild.
- If sccache fails, prefix the Cargo command with `CARGO_BUILD_RUSTC_WRAPPER=` (for example, `CARGO_BUILD_RUSTC_WRAPPER= cargo build --release -p hull-app`). Keep the selected `CARGO_TARGET_DIR` set.
- The task runner kills commands at 600 seconds. Start a long build detached with `nohup`, send its output to a log file, and poll the log.

### Tests

- Name tests for the behavior they protect (`routine_wakes_dormant_seat`), never for a slice or work package (`slice05_*`, `f5a2_*`, `w2a_*`).
- Write a test only when an architect would call it worth keeping: it guards behavior people rely on, a tricky edge, or a failure that would be costly or silent. Prefer a few meaningful tests over many shallow ones.
- No tests for trivial getters, plumbing, one-line wrappers, or things the compiler already guarantees. No tests that mirror the implementation line by line.
- Slice acceptance runs are proof for the PR, not a permanent file. Keep one only if it would catch a real regression, and fold it into the feature's normal tests.
- Any end-to-end test, acceptance test or demo that exercises a model path runs once against a real model with a tiny prompt ("hi" is enough). Use the cheapest: Claude Haiku 5.5 and GPT-6 Luna, both on low effort. Never use bigger models or long prompts. Keep fake providers for fast unit checks and failures a real model cannot reproduce. Show the real run's output in "Show it".

### Pull requests

- Keep each PR cohesive. Include code, tests, and docs together when they deliver the same change. Owner-directed project or workflow guidance updates may be docs-only.
- Target `staging`. Always pass `--base staging` to `gh pr create` and verify the PR base before merging. Get one reviewer OK. For UI changes, attach screenshots from the shared `dev` build (light and dark where relevant), not a per-PR app build.
- Label every PR with its conventional-commit type (`fix`, `feat`, `docs`, `refactor`, `test`, `perf`) and, when one applies, its area (`app`, `runtime`, `store`, `providers`, `voice`, `mcp`). The type and area come from the PR title prefix. Add the labels when you open the PR.
- Build the simplest thing that fully solves the problem, and keep each PR small enough for a person to review and understand. The reviewer pushes back on complexity without a clear reason. Never trade away reliability on data-loss or send paths.
- Title: keep the type prefix, then plain English for what the user can now do (`feat(app): Projects now show their seats in the sidebar`, `fix(runtime): Answered questions now resume blocked work`). No ticket jargon or internal names after the colon.
- Description: written for Tayo, not another engineer. Show what changed and, for non-visual work, the command or test that demonstrates it.
- Attach UI screenshots from the terminal, never the browser: `gh pr comment <n> --body "..." --attach ./after.png#alt text` (also works on `gh pr create` and `gh pr edit`). Needs gh 2.99 or newer.
- Update the slice's `PROGRESS.md` in the same PR. A slice is not done until every box in its SPEC proof contract is ticked and its `Acceptance gaps` list is empty. The PR that closes a gap ticks the box or removes the line, with evidence. Main-lead checks both.
- Review is real: the reviewer reads the diff and "Show it", and runs or views the feature before approving. A rubber stamp is a miss. The reviewer rejects a PR that adds a slice-named test file or leaves obvious dead code in the area it touched.
- Write new PR and review comments in concise plain English: lead with the finding or decision and its impact, include essential evidence and the next step, and link details when useful.
- Replacement designs delete the old code, UI, tests and docs in the same PR; the reviewer checks that the old path is removed.
- When a PR creates a real follow-up, record it under Open nits in `missions/hull-v1/NOTES.md`, not only in the PR text.

## UI work

Start from the user's job in ia.md, then the proven pattern it names (Linear, Zed, Codex, Conductor, Cursor, Mobbin). gpui-component and gpui-kit are our UI library. Screenshots come from `scripts/ui-capture` and stay out of git. The designer grades the running release build against Zed and Zeron.

Register app command shortcuts in `crates/app/src/keymap.rs`; use its named actions and editable keymap for dispatch, displayed bindings and Settings > Shortcuts. Local text editing and focus traversal remain separate; not every existing command is migrated. Reuse `list_nav.rs` for matching list stepping and `format.rs` for compact relative ages; reuse `components/list_state.rs` for matching loading/empty/error states. Routines is its first consumer, not evidence of all-screen adoption.

Screenshots are window-only (scripts/ui-capture or screencapture -l <window id>), never full screen, so nothing outside Hull is captured.

- Evidence proves only what it shows: isolated offscreen frames cover the captured state, and behavior tests cover the actions they exercise. Use a native run only for interactions those proofs leave unproven. Do not repeat custody or hash checks.

UI quality, kept light (no extra gates, tests or lints):

- Before introducing a new interaction pattern, the designer names the standard macOS, VS Code, Slack or Linear convention it follows; the reviewer rejects nonstandard alternatives.
- Use the tokens in `crates/app/src/theme.rs` (colors, type sizes, spacing, radii) instead of raw numbers or colors. If one is missing, add it there.
- Apply source licenses: study MIT, Apache and similar references and write our own code. GPL references are learn-only. Using crates as dependencies is fine. We do not copy code from other repos. Hand-roll only with a reason.
- Every interactive row and button has hover (spanning the full row), selected, pressed and focus states, short transitions, a tooltip on icon-only buttons, and a keyboard path. Put new state styling in `theme.rs` so every screen gets it.
- For a new screen, the designer first posts one annotated reference crop to build to. Agree before building, review the same build. For UI work, the builder, designer and reviewer agree up front on what good looks like, including the awkward states, so review at the end confirms and does not discover. Share an early screenshot while building so problems surface before the PR is ready. Review and QA the builder’s published build and screenshots, and rebuild only if the code changed since. Docs-only changes need no visual re-review. The designer clicks through the key flow once per slice acceptance, by mouse and keyboard, not per PR.
- Prefer shared components for repeated UI. Design docs should describe intended alignment, spacing, and edge treatment. The designer normally checks alignment across the whole screen and in the running app at its smallest and largest window sizes.

Polish bar for every UI PR. Before opening it, look at your own screenshots as the harshest critic would and fix what you find. The designer grades the same bar.

- **At home next to the best reference app?** Put the screenshot beside the closest reference. Any gap you can name (spacing, weight, alignment, colour, density) is a defect to fix.
- **Try to break it.** Real, awkward data: very long and very short text, many items and none, loading, failure, small and large windows, light and dark.
- **Every element earns its place and is obviously what it is.** Nothing crooked, cramped, clipped or half-styled. Things that look the same behave the same. Things that do something look clickable.
- **The user is never lost.** They can tell where they are, what state things are in, and what to do next, including on empty and error screens.
- **Show the evidence.** Current screenshots that cover the awkward cases, not just the happy path.
- **Shared pieces touch many screens.** If a PR changes a shared component or `theme.rs` (HullRow, list_row, focus ring, tokens), screenshot every screen that uses it, not just the one the PR is about, and say which screens you looked at. A look at each, not a new test.

## Research before building

Ten reference apps are cloned in `~/.openrig/workspace/reference`: zed, zeron, gpui-component, hummingbird, tty7, arbor, zedis, sonora, waku and runner. Before building any piece, read how they build it and check the web for current standards and APIs. Then write our own code to that standard. Learn only, never copy. Name the files and sources you learned from in the PR body.

## Principles

- Minutes, not hours. No padded deadlines and no waiting for slots. A seat that needs nothing starts now.
- Fix concrete friction at the simplest existing seam. Try existing tools before adding support machinery, and reassess if it starts to exceed the task. Verify the real outcome, preserve owner data, remove temporary scaffolding, and update authoritative guidance only when an improvement proves useful. Avoid duplicate processes, ledgers, gates or seats without a concrete need.
- Seats never wait on each other. If blocked, pick the next independent step.
- Only the lead sends orders. One message, one owner, one outcome.
- Process is build, check, one review, merge. Adding a gate needs Tayo's say-so. No other gates, status PRs, proof files or grade records.
- Perform routine reversible reloads and restarts with a simple recovery path, without permission loops or elaborate proofs. Slow down for irreversible actions, customer impact, secrets or real risk of unrecoverable work.
- Changing tool behaviour (jcode, OpenRig, herdr forks) needs a before and after measurement from real logs.
- Docs are 5 to 10 percent of the work. If a doc doesn't change what someone builds next, delete it.

## Rules

- When it improves the change, remove dead, duplicate, or overbuilt internals in the touched area. Preserve `GOAL.md` and `GOAL-V2.md` capabilities, especially correctness on send, persistence, and data-loss paths. Keep larger refactors separate.
- When a bug is found, ask once why the process missed it. Update one general guidance line only if the answer applies broadly. Otherwise, fix the bug without adding process.

- Delete outright. Never move things to backup or archive folders. Git history is the backup.
- No em dashes in docs or UI copy. Plain wording.
- Never print or commit keys or tokens.
- Production code should handle errors from its own state without panicking. Prefer returning an error or degrading gracefully. Fix `unwrap()` and `expect()` paths you touch.
- Prefer `libc::kill` to shelling out to `/bin/kill`.
- Keep test-only helpers and SQL in test modules, not production files.
