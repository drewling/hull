# Hull agent guide

## Top goals

- Build the running Hull app; Tayo judges the app, not documents.
- Preserve `GOAL.md` and `GOAL-V2.md` goals. V2 includes reusable skills and commands, lifecycle hooks, sourced web research, agent-run teams, and one same-store operator.
- Hull is alpha. Build the simplest thing that works, with ordinary error handling. No recovery journals, leases, inventories, fences, or coordinators unless something real has broken.
- No migrations in alpha: schema changes just start fresh data. Do not add migration steps, tests or recovery code.
- Prefer existing seams; add no machinery without a concrete need.
- Before opening a PR, delete what you added that the feature works without: extra states, journals, coordinators, wrappers, and tests that only assert internal structure. If a simple version works, ship it.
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
4. Open PRs against `staging`, not `main`. A PR is mergeable when its checks are green and it leaks no secret. The reviewer (or the author, if the reviewer is busy) merges it right away. No approval handoffs, no independent-review step, no waiting on another seat. Merge each PR independently; do not batch merges.
5. The author runs fmt, strict Clippy (`-D warnings`) and tests once on the PR head and says so in the description. The reviewer reviews the code and merges without re-running the build, unless a check is shown failing. Do not re-test integrated trees per PR. If the merge reports a conflict, the owner merges `staging` in and pushes. Every push to `staging` runs fmt, Clippy and tests automatically. Green fast-forwards `main` to that exact SHA. Red files one rig queue item to main-lead with the run URL, head author and failing tests; main-lead routes the fix as a normal PR. Nobody dispatches or promotes by hand. Staging PRs use merge commits, never squash or rebase.
6. Every pushed branch ends as a merged PR or is deleted. Never push review checkouts. Seats clean up their own merged unused branches.
7. After merging a PR, remove its disposable seat target with `scripts/cleanup-merged-target.sh <PR> <.hull-target-suffix>`. The script verifies the merge and protects `dev`, `staging`, `runner-2`, and the current seat's permanent target.

`rig queue create` persists a work item and sends a destination nudge by default unless `--no-nudge` is used. `rig queue undelivered` lists pending items whose create-path nudge failed. Check queue ownership and pickup when it matters to the work.

Keep a small ready queue for each role where useful work exists. When a seat claims its last ready item, notify the lead to refill it. Do not wait for a periodic backstop.

`rig queue handoff` is for real transfers of work to a successor, including research handed to an implementation owner. Check pickup when it matters and report pending delivery honestly. Use `rig queue create` for unrelated follow-ons, and never invent a successor relationship.

### Worktrees

- One worktree per seat, named for the seat. Never create others (no per-slice, per-task, scratch or /tmp ones).
- Your own seat folder is permanent. Never remove it, even after a merge. Only remove extra folders you made beyond it, and only when they hold no uncommitted work.
- After a merge, delete the merged remote branch and switch to a new branch inside your seat folder.
- Never delete another seat's folder or anything with uncommitted work.
- If your permanent worktree is missing, inspect the exact path, `git worktree list`, and local/remote branches. Restore that path on its existing task branch, or use the authorized base when no task branch exists. Never edit the shared checkout or create a per-task worktree.

### Building

- `dev` and `staging` use separate `CARGO_TARGET_DIR`s (for example, `~/.hull-target-dev` and `~/.hull-target-staging`) and may build in parallel. Do not build a separate app per PR; use the shared `dev` build for UI review and screenshots.
- If a change breaks staging, revert or drop it from staging, then validate the new head.
- Native launches and the shared dev build use the normal Hull data directory, so sign-ins and keys persist. A scratch `--data-dir` is optional for tests that need a clean state. Revisit this rule when Hull leaves alpha. Preserve scratch native data; close your own proof apps when capture finishes.
- On macOS, the workspace compiler wrapper signs `hull` and `hull-app` after every link with a valid Apple Development identity (`com.hull.desktop.dev`, `com.hull.desktop.app`), so Keychain approval survives rebuilds. `HULL_DEV_SIGN_IDENTITY` selects a certificate fingerprint. Without an identity, builds still succeed. Changing the wrapper forces a one-time workspace rebuild.
- `.cargo/config.toml` runs sccache (`brew install sccache`, 30 GB cap) in front of `scripts/dev-rustc`, so dependencies compile once across seats and CI. If a signed output breaks, remove its `rustc-wrapper` line.
- The task runner kills commands at 600 seconds. Start a long build detached with `nohup`, send its output to a log file, and poll the log.

### Tests

- Name tests for the behavior they protect (`routine_wakes_dormant_seat`), never for a slice or work package (`slice05_*`, `f5a2_*`, `w2a_*`).
- Write a test only when an architect would call it worth keeping: it guards behavior people rely on, a tricky edge, or a failure that would be costly or silent. Prefer a few meaningful tests over many shallow ones.
- No tests for trivial getters, plumbing, one-line wrappers, or things the compiler already guarantees. No tests that mirror the implementation line by line.
- For Runtime tool schema changes, check the supported keywords in `crates/runtime/src/tool_schema.rs` and run tool-registration tests; an unsupported keyword rejects the Runtime.
- Slice acceptance runs are proof for the PR, not a permanent file. Keep one only if it would catch a real regression, and fold it into the feature's normal tests.
- Any end-to-end test, acceptance test or demo that exercises a model path runs once against a real model with a tiny prompt ("hi" is enough). Use the cheapest: Claude Haiku 5.5 and GPT-6 Luna, both on low effort. Never use bigger models or long prompts. Keep fake providers for fast unit checks and failures a real model cannot reproduce. Show the real run's output in "Show it".

### Pull requests

- Keep each PR to one behavior change. For new behavior aim for about 300 changed lines. Deletion and simplification PRs have no size cap: one PR can remove a whole area, as large as it needs to be, so long as it keeps GOAL capabilities and send/persist/secret safety.  Build the simplest thing that fully solves the problem. Reviewers push back on complexity without a clear reason. A PR merges when fmt, strict Clippy, and its tests pass on its own head. Reviewers block for a failing check, a leaked secret, unrequested machinery (extra layers, files, settings or state beyond the title), or a UI PR whose touched screen scores under the rubric pass mark. Crash, race, and data-loss worries are notes or unchecked SPEC boxes, not blockers.
- Target `staging`. Always pass `--base staging` to `gh pr create` and verify the PR base before merging. For any `app` PR that changes visuals, attach one full-screen after frame from the shared `dev` build, not a per-PR app build, and state what still looks rough or why not.
- Label every PR with its conventional-commit type (`fix`, `feat`, `docs`, `refactor`, `test`, `perf`) and, when one applies, its area (`app`, `runtime`, `store`, `providers`, `voice`, `mcp`). The type and area come from the PR title prefix. Add the labels when you open the PR.
- Include code, tests, and docs together when they deliver the same change. Owner-directed project or workflow guidance updates may be docs-only.
- Record findings outside the current PR scope as unchecked items in the relevant SPEC instead of expanding the PR.
- Title: keep the type prefix, then plain English for what the user can now do (`feat(app): Projects now show their seats in the sidebar`, `fix(runtime): Answered questions now resume blocked work`). No ticket jargon or internal names after the colon.
- Description: written for Tayo, not another engineer. Show what changed and, for non-visual work, the command or test that demonstrates it.
- Attach UI screenshots from the terminal, never the browser: `gh pr comment <n> --body "..." --attach ./after.png#alt text` (also works on `gh pr create` and `gh pr edit`). Needs gh 2.99 or newer.
- Tick the slice's `PROGRESS.md` box in the same PR when it finishes one. A slice is done when its SPEC boxes are ticked or cut.
- Every PR: the reviewer checks the diff does what the title says and no more (the machinery check). UI PRs are also scored as a whole screen, using the running app, against the closest reference and the screen's spec, on the 10 measures in [docs/design/ui-review-rubric.md](docs/design/ui-review-rubric.md). A touched screen must reach 9, and does not merge without that scored comment. "Needs an after frame" or "looks fine" does not count. A slice-named test file or leftover dead code is a note for a follow-up, not a block.
- Write new PR and review comments in concise plain English: lead with the finding or decision and its impact, include essential evidence and the next step, and link details when useful.
- Replacement designs delete the old code, UI, tests and docs in the same PR; the reviewer checks that the old path is removed.
- When a PR creates a real follow-up, record it under Open nits in `missions/hull-v1/NOTES.md`, not only in the PR text.

## UI work

Start from the user's job in ia.md, then the proven pattern it names (Linear, Zed, Codex, Conductor, Cursor, Mobbin). gpui-component and gpui-kit are our UI library. Screenshots come from `scripts/ui-capture` and stay out of git. The designer grades the running release build against Zed and Zeron.

Register app command shortcuts in `crates/app/src/keymap.rs`; use its named actions and editable keymap for dispatch, displayed bindings and Settings > Shortcuts. Local text editing and focus traversal remain separate; not every existing command is migrated. Reuse `list_nav.rs` for matching list stepping and `format.rs` for compact relative ages; reuse `components/list_state.rs` for matching loading/empty/error states. Routines is its first consumer, not evidence of all-screen adoption.

Use the shared `dev` build and existing `scripts/ui-capture` route for UI proof. Launch an app for captures or tests with `scripts/ui-capture/launch.sh DATA_DIR [APP_ARGS]` (a scratch data dir, one-shot launchctl job, expires after 30 minutes). Do not create your own launchd jobs or plists for Hull captures or tests. Only the CI runners and the disk-sweep jobs may exist. Inspect and attach relevant frames with `gh pr comment --attach`, name the build, and label simulated states. Evidence proves only what it shows. The builder gets useful design feedback; report concrete blockers and keep independent work moving.

UI quality, kept light (no extra gates, tests or lints):

- Follow standard macOS, VS Code, Slack or Linear interaction conventions.
- `scripts/token-ratchet.sh` counts raw colours, text sizes and spacing outside `theme.rs`. It fails if a count goes up. When you migrate strays, run it with `--update` and commit the lower baseline.
- Captures and fixtures use the real components and theme, never a hand-built copy of header, sidebar or composer. The existing off-screen capture path stays as is.
- A new screen gets 2 or 3 layout directions built from the real app, and product-partner picks one before building.
- Tests assert behaviour and data, not markup, classes, layout or snapshots.
- Use the tokens in `crates/app/src/theme.rs` (colors, type sizes, spacing, radii) instead of raw numbers or colors. If one is missing, add it there.
- Apply source licenses: study MIT, Apache and similar references and write our own code. GPL references are learn-only. Using crates as dependencies is fine. We do not copy code from other repos. Hand-roll only with a reason.
- Every interactive row and button has hover (spanning the full row), selected, pressed and focus states, short transitions, a tooltip on icon-only buttons, and a keyboard path. Put new state styling in `theme.rs` so every screen gets it.
- Prefer shared components for repeated UI. Check awkward states and alignment across window sizes where relevant.

Polish bar for every UI PR. Inspect screenshots critically and fix what you find.

- **At home next to the best reference app?** Put the screenshot beside the closest reference. Any gap you can name (spacing, weight, alignment, colour, density) is a defect to fix.
- **Try to break it.** Real, awkward data: very long and very short text, many items and none, loading, failure, small and large windows, light and dark.
- **Every element earns its place and is obviously what it is.** Nothing crooked, cramped, clipped or half-styled. Things that look the same behave the same. Things that do something look clickable.
- **The user is never lost.** They can tell where they are, what state things are in, and what to do next, including on empty and error screens.
- **Show the evidence.** Attach screenshots and report unshown cases honestly.
- UI PRs show ONE full-screen after frame (no before frame) and answer in the body: what still looks rough here? Honest nothing is fine. Review each screen as a whole against the Mobbin set in `docs/design/`; build shared parts once and reuse them.
- **Shared pieces touch many screens.** Check affected screens and report what was actually seen.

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

- When it improves the change, remove dead, duplicate, or overbuilt internals in the touched area. Preserve `GOAL.md` and `GOAL-V2.md` capabilities. Keep larger refactors separate.
- When a bug is found, ask once why the process missed it. Update one general guidance line only if the answer applies broadly. Otherwise, fix the bug without adding process.

- Delete outright. Never move things to backup or archive folders. Git history is the backup.
- No em dashes in docs or UI copy. Plain wording.
- Never print or commit keys or tokens.
- Write the plain version first. Add a lease, fence, journal, replay, cursor, hash, retry identity or second variant of an existing function only in the PR that fixes a failure you saw, and name that failure in the PR.
- Production code should handle errors from its own state without panicking. Prefer returning an error or degrading gracefully. Fix `unwrap()` and `expect()` paths you touch.
- Prefer `libc::kill` to shelling out to `/bin/kill`.
- Keep test-only helpers and SQL in test modules, not production files.
