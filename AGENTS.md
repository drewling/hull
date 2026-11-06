# Hull agent guide

This file is the rule book. If a skill, role guidance or the rig's CULTURE.md disagrees with it, this file wins. CULTURE.md covers who does what on the team.

## Top goals

- Build the running Hull app; Tayo judges the app, not documents.
- Preserve `GOAL.md` and `GOAL-V2.md` goals. V2 includes reusable skills and commands, lifecycle hooks, sourced web research, agent-run teams, and one same-store operator.
- Hull is alpha. Build plain: the simplest thing that works, with ordinary error handling, through existing seams. Add a lease, fence, journal, replay, cursor, hash, retry identity, coordinator or second variant of a function only in the PR that fixes a failure you saw, and name that failure. Before opening a PR, delete what the feature works without.
- No migrations in alpha: schema changes just start fresh data.
- Work in minutes, not hours. Docs are 5 to 10 percent of the work; delete a doc that doesn't change what someone builds next.

Hull is a fast, lightweight Rust and GPUI desktop app for teams of AI agents. Agents manage the team; the only manual team-setting control is changing a seat's provider/model.

## Where things are

- [GOAL.md](GOAL.md) is the V1 source of truth. [PRODUCT.md](PRODUCT.md) describes the product. The [hull-v1 notes](missions/hull-v1/NOTES.md) contain the current restart path, active priorities and open nits; current status is in [PROGRESS](missions/hull-v1/PROGRESS.md). Each active slice has a `SPEC.md` and `PROGRESS.md`.
- [GOAL-V2.md](GOAL-V2.md) defines the V2 direction. The planned mission is in [SPEC](missions/hull-v2/SPEC.md), current status is in [PROGRESS](missions/hull-v2/PROGRESS.md), and slice plans are under [missions/hull-v2/slices](missions/hull-v2/slices/). Planned work is not shipped or accepted evidence.
- `docs/design/ia.md` is the UX authority: every screen, its user job, its references, and the build order. `docs/design/references/` is the one UI reference set.
- `docs/architecture/` holds the runtime contracts. `DECISIONS.md` holds calls made for Tayo. `docs/CONVENTIONS.md` holds naming.
- Code is in `crates/`. The app is `crates/app` and uses only the Runtime facade for Store and provider APIs, never direct `hull_store` or `hull_providers` dependencies.

## How work flows

1. Own throughput, progress, and quality for the assigned outcome. Take the next step from the slice `PROGRESS.md`; keep independent work moving when blocked.
2. Work in your own `.worktrees/<seat>` worktree. Your seat worktree is permanent.
3. Merge feature branches into shared `dev` at any time without review or a gate. Each push to `dev` rebuilds the shared app in CI. A started build always finishes, so a build is always ready. Use it for UI review and screenshots, and never build it by hand. After Rust CI passes, each same-repo PR update in a stack rooted at `staging` is merged into `dev`, parent layer first; failed, stale and fork updates, and layers whose parent is not green, are skipped. Never merge `dev` into a feature branch: `dev` is for viewing, and pulling it in pollutes the PR. A conflict is reported on the PR: resolve it on `dev` by merging the PR branch into `dev` by hand, or reset `dev` to `staging` and re-merge the open heads.
4. Target `staging`, not `main`, for standalone PRs and the bottom of each stack. The reviewer merges stacks bottom-up; a merged layer auto-retargets the next.
5. PR CI confirms the changed paths. Docs-only PRs skip Rust checks, and other PRs run fmt, strict Clippy and tests. The reviewer does not re-run checks CI ran. Do not re-test integrated trees per PR. If a stack merge reports a conflict, run `gh stack rebase`, then `gh stack push`; for a standalone PR, merge `staging` into its branch and push. Every non-docs push to `staging` runs fmt, Clippy and tests automatically. Green fast-forwards `main` to that exact SHA. Red files one rig queue item to main-lead with the run URL, head author and failing tests; main-lead routes the fix as a normal PR. Nobody dispatches or promotes by hand. Staging PRs use merge commits, never squash or rebase.
6. Every pushed branch ends as a merged PR or is deleted. Never push review checkouts. Seats clean up their own merged unused branches.
7. After merging a PR, remove its disposable seat target with `scripts/cleanup-merged-target.sh <PR> <.hull-target-suffix>`. The script verifies the merge and protects `dev`, `staging`, `runner-2`, and the current seat's permanent target.

`rig queue create` routes work and sends a destination nudge by default unless `--no-nudge` is used. `rig queue undelivered` lists pending items whose create-path nudge failed. Check ownership and pickup when it matters; slice SPEC/PROGRESS and mission NOTES remain the product and acceptance record.

When a seat finishes a piece of work it takes the next open box in its own slice PROGRESS, or the nearest open slice if its own has none. To claim a box, put your seat name on that line in the same PR, as slice 14 does. Do not wait to be assigned work.

`rig queue handoff` is for real transfers of work to a successor, including research handed to an implementation owner. Check pickup when it matters and report pending delivery honestly. Use `rig queue create` for unrelated follow-ons, and never invent a successor relationship.

### Stacked PRs

- Use `gh stack` and `~/.jcode/skills/gh-stack` for dependent work. One slice is one stack; its PROGRESS links the stack, not a PR list.
- Split mixed logic and screen changes into a logic layer and a UI layer. Logic merges on green CI and code review; UI also needs a cold 9.
- Never wait for review or score: once a layer is up, run `gh stack add <branch>` and start the next. Fix review findings in the lower layer, then run `gh stack rebase --upstack`.
- The reviewer merges bottom-up with `gh stack merge` or auto-merge. Seats then run `gh stack sync --prune`.
- Force-push is allowed on any branch (Tayo, 2026-11-06). On `staging` and `main`, prefer a revert, since `main` promotes from green `staging`.
- Push each layer as soon as it builds. Never hold unpushed work for more than an hour; a small layer up beats a perfect local branch.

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
- Never run a newly built `hull` against the real data directory for auth checks, since a new binary path can trigger a Keychain prompt. Use the shared `~/.hull-target-dev/release/hull`, or set `HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1` with a scratch `--data-dir`.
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

- Keep each layer to one behavior change. For new behavior aim for about 300 changed lines. Deletion and simplification PRs have no size cap: one PR can remove a whole area, as large as it needs to be, so long as it keeps GOAL capabilities and send/persist/secret safety.
- **Merge rule:** each layer merges when CI is green, it leaks no secret, it passes the reviewer's code review (below), and, for any layer that changes visuals, the cold rubric score reaches 9 (design-researcher, see the rubric). Nothing else blocks. Docs-only PRs (no code, no build or CI config) merge straight away, with no wait for CI and no review. A bug the reviewer can show (a failing input, a broken path) blocks; a speculative crash, race or data-loss worry is a note.
- The bottom layer targets `staging`; upper layers target the layer below (`gh stack submit` sets this). Standalone PRs target `staging`. For any layer that changes visuals, attach one full-screen after frame from the shared `dev` build (add a before frame only when it replaces visible UI), and state honestly what still looks rough.
- Label every PR with its conventional-commit type (`fix`, `feat`, `docs`, `refactor`, `test`, `perf`) and, when one applies, its area (`app`, `runtime`, `store`, `providers`, `voice`, `mcp`). The type and area come from the PR title prefix. Add the labels when you open the PR.
- Include code, tests, and docs together when they deliver the same change. Owner-directed project or workflow guidance updates may be docs-only.
- Findings outside the PR's scope go as a line in that screen's or area's slice PROGRESS, not into the PR and not the queue. Post-merge findings do the same within the hour. The queue is only for hand-offs.
- Title: keep the type prefix, then plain English for what the user can now do (`feat(app): Projects now show their seats in the sidebar`, `fix(runtime): Answered questions now resume blocked work`). No ticket jargon or internal names after the colon.
- Description: written for Tayo, not another engineer. Show what changed and, for non-visual work, the command or test that demonstrates it.
- Attach UI screenshots from the terminal, never the browser: `gh pr comment <n> --body "..." --attach ./after.png#alt text` (also works on `gh pr create` and `gh pr edit`). Needs gh 2.99 or newer.
- Tick the slice's `PROGRESS.md` box in the same PR when it finishes one. A slice is done when its SPEC boxes are ticked or cut.
- review-reviewer reviews the code of every PR; when it is busy, any idle seat that did not write the layer reviews instead. The reviewer blocks on any of these:
  - **Machinery:** the diff does more than the title says (unrequested layers, files, settings or state).
  - **Duplication:** it adds a helper, type, component or path that already exists in the codebase instead of reusing or extending it. Name the existing one.
  - **Quality:** code a competent reader would have to untangle (unclear names, needless indirection, copy-pasted blocks, dead code or an old path left behind).
  - **Bugs:** a defect the reviewer can show.
- Review findings go in one PR comment, not in review files.
- On UI PRs, design-researcher scores the whole touched screen cold, seeing only the running dev build and the reference, never the PR text, self-score or earlier review rounds, per [docs/design/ui-review-rubric.md](docs/design/ui-review-rubric.md). If it is busy, any seat that has not touched the PR can score; never the author or the designer who guided it. design-designer guides fixes during the PR and does not give the merge score. The first cold score lists every gap keeping any measure under 9 and the author fixes them in one push; a later round adds a gap only if the fix caused it. Re-review only on a new commit; the same head gets no new comment. A touched screen must reach 9, and the PR does not merge without that scored comment. Authors answer honestly; the scorer is hyper critical. A slice-named test file is a note, not a block.
- Write new PR and review comments in concise plain English: lead with the finding or decision and its impact, include essential evidence and the next step, and link details when useful.
- Replacement designs delete the old code, UI, tests and docs in the same PR.

## UI work

Start from the user's job and the references that `docs/design/ia.md` names for the screen, all from `docs/design/references/`. Compare with those, not other apps. Then follow the screen's spec in `docs/design/screens/` and `docs/design/patterns.md`. Any change to what a user sees on a screen starts from its spec. If the spec doesn't cover it, design-designer updates the spec first and product-partner answers product questions. A new screen gets 2 or 3 layout directions built from the real app, and product-partner picks one. gpui-component and gpui-kit are our UI library. Screenshots come from `scripts/ui-capture` and stay out of git.

Register app command shortcuts in `crates/app/src/keymap.rs`; use its named actions and editable keymap for dispatch, displayed bindings and Settings > Shortcuts. Local text editing and focus traversal remain separate; not every existing command is migrated. Reuse `list_nav.rs` for matching list stepping and `format.rs` for compact relative ages; reuse `components/list_state.rs` for matching loading/empty/error states. Routines is its first consumer, not evidence of all-screen adoption.

Use the shared `dev` build and existing `scripts/ui-capture` route for UI proof. Launch an app for ordinary captures or tests with `scripts/ui-capture/launch.sh DATA_DIR [APP_ARGS]` (a scratch data dir, one-shot launchctl job, expires after 30 minutes). Do not create your own launchd jobs or plists for Hull captures or tests. Only the CI runners and the disk-sweep jobs may exist. The only exception is the owner-authorized OpenRouter proof: invoke `scripts/ui-capture/capture.sh` directly with its repository-key wrapper, and do not pass that credential through launchd. This exception is limited to that proof and does not change the normal launch rule. Inspect and attach relevant frames with `gh pr comment --attach`, name the build, and label simulated states. Evidence proves only what it shows. The builder gets useful design feedback; report concrete blockers and keep independent work moving.

UI building rules:

- Follow standard macOS interaction conventions.
- `scripts/token-ratchet.sh` counts raw colours, text sizes and spacing outside `theme.rs`. It fails if a count goes up. When you migrate strays, run it with `--update` and commit the lower baseline.
- Captures and fixtures use the real components and theme, never a hand-built copy of header, sidebar or composer. The existing off-screen capture path stays as is.
- Every UI box in a slice PROGRESS carries a spec link. design-designer keeps the links ahead of the builders. A seat with no link asks the designer before building.
- Tests assert behaviour and data, not markup, classes, layout or snapshots.
- Use the tokens in `crates/app/src/theme.rs` (colors, type sizes, spacing, radii) instead of raw numbers or colors. If one is missing, add it there.
- Apply source licenses: study MIT, Apache and similar references and write our own code. GPL references are learn-only. Using crates as dependencies is fine. We do not copy code from other repos. Hand-roll only with a reason.
- Every interactive row and button has hover (spanning the full row), selected, pressed and focus states, short transitions, a tooltip on icon-only buttons, and a keyboard path. Put new state styling in `theme.rs` so every screen gets it.
- Prefer shared components for repeated UI. Check awkward states and alignment across window sizes where relevant.

Before opening a UI PR, score your own screen with the rubric and fix what you find. Try to break it with awkward data, sizes, states and themes. Shared pieces touch many screens: check them and report what you actually saw.

## Research before building

For code, not screen design, ten reference apps are cloned in `~/.openrig/workspace/reference`: zed, zeron, gpui-component, hummingbird, tty7, arbor, zedis, sonora, waku and runner. Before building any piece, read how they build it and check the web for current standards and APIs. Then write our own code to that standard. Learn only, never copy. Name the files and sources you learned from in the PR body.

## Principles

- No padded deadlines and no waiting for slots. A seat that needs nothing starts now.
- A hand-off can’t add restrictions beyond AGENTS.md. Captures and tests may use Tayo’s real data and the running dev app.
- Fix concrete friction at the simplest existing seam. Verify the real outcome, preserve owner data, remove temporary scaffolding. Avoid duplicate processes, ledgers, gates or seats.
- Never end a turn waiting. If blocked, unblock it yourself (merge into `dev`, run `gh stack rebase` or merge `staging` into a standalone PR, fix the conflict) or take other work. A red `dev` never stops pushes to PR branches. Report only a blocker nobody in the rig can clear.
- The lead sets priorities. A seat with nothing assigned takes the top open box in its slice PROGRESS (or the nearest open slice), names itself on it and starts, without asking. One message, one owner, one outcome.
- Process is build, check, one code review (plus the cold rubric score on UI PRs), merge. Adding a gate needs Tayo's say-so. No other gates, status PRs or proof files.
- Perform routine reversible reloads and restarts with a simple recovery path, without permission loops or elaborate proofs. Slow down for irreversible actions, customer impact, secrets or real risk of unrecoverable work.

## Rules

- When it improves the change, remove dead, duplicate, or overbuilt internals in the touched area. Preserve `GOAL.md` and `GOAL-V2.md` capabilities. Keep larger refactors separate.
- When a bug is found, ask once why the process missed it. Update one general guidance line only if the answer applies broadly. Otherwise, fix the bug without adding process.

- Delete outright. Never move things to backup or archive folders. Git history is the backup.
- No em dashes in docs or UI copy. Plain wording.
- Never print or commit keys or tokens.
- Production code should handle errors from its own state without panicking. Prefer returning an error or degrading gracefully. Fix `unwrap()` and `expect()` paths you touch.
- Prefer `libc::kill` to shelling out to `/bin/kill`.
- Keep test-only helpers and SQL in test modules, not production files.
