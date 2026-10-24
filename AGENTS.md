# Hull agent guide

Hull is a fast, lightweight desktop app, fully in Rust (GPUI), for running teams of AI agents. Build the app, not documents. Tayo judges only the running app.

## Where things are

- `GOAL.md` is the source of truth. `PRODUCT.md` is the product shape.
- `docs/design/ia.md` is the UX authority: every screen, its user job, its reference pattern, and the build order.
- The mission is `missions/hull-v1`. It has 8 slices: 01 research and spec, 02 architecture, 03 foundation (all three done), then 04 UI and seat view, 05 doing the work, 06 user model, 07 autonomy, 08 voice, accepted in that order. Start at `missions/hull-v1/NOTES.md`. Each has a `SPEC.md` (what done means) and a `PROGRESS.md` (what is built, what is next, in order).
- `docs/architecture/` holds the runtime contracts. `DECISIONS.md` holds calls made for Tayo. `docs/CONVENTIONS.md` holds naming.
- Code is in `crates/`. The app is `crates/app`.

## How work flows

1. Take the next step from the slice `PROGRESS.md`.
2. Branch from main, in your own `.worktrees/<seat>` worktree. One worktree per seat, named for the seat. Never create other worktrees (no per-slice, per-task, scratch or /tmp ones). Keep the repo lean as you go. Tests are named for the behavior they protect (`routine_wakes_dormant_seat`), never for a slice or work package (`slice05_*`, `f5a2_*`, `w2a_*`). Write a test only when an architect would call it worth keeping: it guards behavior people rely on, a tricky edge, or a failure that would be costly or silent. No tests for trivial getters, plumbing, one-line wrappers, or things the type system or compiler already guarantees, and no tests that mirror the implementation line by line. Prefer a few meaningful tests over many shallow ones. Slice acceptance runs are proof that goes in the PR, not a permanent file: keep a test only if it would catch a real regression, and fold it into the feature's normal tests. When your PR touches an area, delete the dead code, duplicate tests and stale files you find there and list what you deleted in the PR. The reviewer rejects a PR that adds a slice-named test file or leaves obvious dead code in the area it touched. Keep `.worktrees/` clean: after your PR merges, delete the merged branch (`git branch -d`, and the remote one) and remove any extra worktree folder you made, so only one folder per seat remains. Never delete another seat's folder or anything with uncommitted work. Switch branches inside your worktree instead.
3. Build it. While iterating use `cargo check -p <crate>` or one targeted test. Once per PR, just before opening it, run `cargo clippy -p <crate> --all-targets -- -D warnings` and `cargo test -p <crate>` through `scripts/cargo-gate`. Run `cargo fmt` without the gate. No build or test on a branch with no change since its last green run.
4. Open one PR per working slice of code, tests and docs together (no docs-only PRs unless a design blocks someone). Aim for a PR a person can see working: a whole screen, command or capability, not one tweak. Fold small fixes and follow-ups into the PR they belong to, or into the next real PR, rather than shipping them alone. The only time to ship small is an urgent break on main. PR title: keep the type prefix, then say in plain English what the user can now do (`feat(app): Projects now show their seats in the sidebar`, `fix(runtime): Answered questions now resume blocked work`, `test(runtime): Real Luna wake survives a restart`). No ticket jargon or internal names after the colon. Description: written for Tayo, not for another engineer. Any PR that changes the app UI must attach its screenshots to the PR (light and dark where relevant), not just say they were captured; a UI PR with no image is not ready to merge. CI is fmt only. Every PR shows what it built: a screenshot if it is visible, otherwise a clear list of what was added and the command or test that demonstrates it (see the PR template). One reviewer OK, then merge to main. Update that slice's `PROGRESS.md` in the same PR. A slice is not done until every box in its SPEC proof contract is ticked and its PROGRESS `Acceptance gaps` list is empty. The PR that closes a gap ticks the box or removes the line, with the evidence in the PR. Main-lead checks both before calling a slice done.
5. Delete the branch. Take the next step.

Builds from every worktree share one target directory, `/Users/light/.hull-target` (set in `.cargo/config.toml`). Do not override it or run `cargo clean`. Binaries are at `/Users/light/.hull-target/{debug,release}/`.

On macOS, Cargo's workspace compiler wrapper automatically signs `hull` and `hull-app` after every debug, release or test link with a valid Apple Development identity. Their stable signing identifiers are `com.hull.desktop.dev` and `com.hull.desktop.app`, so Keychain approval can survive rebuilds. `HULL_DEV_SIGN_IDENTITY` can select a certificate fingerprint when needed. Without a development identity, builds still succeed using the linker's ordinary signature. This does not change credential storage. Only workspace crates use this wrapper, so registry dependencies keep their shared cache keys. Changing the wrapper configuration forces a one-time workspace rebuild, so coordinate its merge with main-lead between seat builds.

Review is real: the reviewer reads the diff and the PR's "Show it" section, and runs or views the feature before approving. A rubber stamp is a miss.

Test with real providers, not only fakes. Any end-to-end test, acceptance test or demo that exercises a model path should run once against a real one with a tiny prompt (a plain "hi" is enough, cost is negligible). Use the cheapest models: Claude Haiku 5.5 on low effort and GPT-6 Luna on low effort. Keep fake-provider tests for fast unit-level checks and for failure cases a real model cannot reproduce on demand. Never use bigger models or long prompts for testing. Show the real run's output in the PR's "Show it" section.

No other gates, status PRs, proof files or grade records. Never force-push or rebase. Merge `origin/main` into your branch if it moves.

## UI work

Start from the user's job in ia.md, then the proven pattern it names (Linear, Zed, Codex, Conductor, Cursor, Mobbin). gpui-component and gpui-kit are our UI library. Screenshots for a PR come from `scripts/ui-capture` and stay out of git. The designer grades the running release build against Zed and Zeron.

UI quality, kept light (no extra gates, tests or lints):
- Use the tokens in `crates/app/src/theme.rs` (colors, type sizes, spacing scale, radii) instead of raw numbers or colors. If one is missing, add it there.
- Before building a row, list, sidebar, form or any widget, look through all ten references in `~/.openrig/workspace/reference` (its README says what each is good for: zeron and runner for agent surfaces, gpui-component for widgets, hummingbird and sonora for polish and motion, zedis for tables and forms, tty7 for terminal and palette, zed for panels, arbor and waku for agent sessions) and start from the closest. MIT and Apache ones (zeron, gpui-component, runner, arbor, tty7, zedis, hummingbird) may be adapted. GPL ones (zed, waku, sonora) are learn only. Say in the PR what you started from. Hand-roll only with a reason.
- Every interactive row and button has hover, selected, pressed and focus states, short transitions, a tooltip on icon-only buttons, and a keyboard path. Put new state styling in `theme.rs` so every screen gets it.
- For a new screen, the designer first posts one annotated reference crop to build to.
- The designer clicks through the key flow once per slice acceptance, by mouse and keyboard, not per PR.
- Polish bar for every UI PR. Before opening it, look at your own screenshots as the harshest critic would, and fix what you find. The designer grades against the same bar.
  - **Would it look at home next to the best reference app?** Put the screenshot beside the closest reference. Any gap you can name (spacing, weight, alignment, colour, density) is a defect to fix, not a note to leave.
  - **Try to break it.** Show the screen with real, awkward data: very long and very short text, many items and none, loading, failure, small and large windows, light and dark. If it only looks right with tidy sample data, it is not done.
  - **Every element earns its place and is obviously what it is.** Nothing crooked, cramped, clipped or half-styled. Things that look the same behave the same. Things that do something look clickable. Nothing is there just because it was easy to add.
  - **The user is never lost.** They can tell where they are, what state things are in, and what to do next, including on empty and error screens.
  - **Show the evidence.** Screenshots in the PR must be current and cover those awkward cases, not just the happy path.

## Research before building

Ten reference apps are cloned in `~/.openrig/workspace/reference`: zed, zeron, gpui-component, hummingbird, tty7, arbor, zedis, sonora, waku and runner. Before building any piece, read how they build it, and check the web for the latest current standards and APIs. Then write our own code to that standard. Learn only, never copy. Name the files and sources you learned from in the PR body.

## Lessons (2026-10-23 reset)

- Minutes, not hours. No padded deadlines and no waiting for slots. A seat that needs nothing starts now.
- Seats never wait on each other. If blocked, pick the next independent step.
- Only the lead sends orders. One message, one owner, one outcome.
- Process is build, check, one review, merge. Adding a gate needs Tayo's say-so.
- Changing tool behaviour (jcode, OpenRig, herdr forks) needs a before and after measurement from real logs.
- Docs are 5 to 10 percent of the work. If a doc doesn't change what someone builds next, delete it.

## Rules

- Delete outright. Never move things to backup or archive folders. Git history is the backup.
- No em dashes in docs or UI copy. Plain wording.
- Never print or commit keys or tokens.
- One heavy Cargo build at a time on this machine (`scripts/cargo-gate` handles it).
- Attach PR screenshots from the terminal, never the browser: `gh pr comment <n> --body "..." --attach ./after.png#alt text` (also works on `gh pr create` and `gh pr edit`). Needs gh 2.99 or newer.

## Leave it tidier

This should be a top-tier repo. Whenever you touch code, leave it better than you found it, in the same PR. No separate cleanup PRs needed.

- Big files (`runtime/src/lib.rs`, `store/src/lib.rs`, `app/src/shell.rs`) should shrink. If you work in one, move the related code you touch into its own well-named module. Be bold about it.
- Production code shouldn't panic on its own state. Prefer returning an error or degrading gracefully to `unwrap()` or `expect()`, and fix any you pass.
- Prefer `libc::kill` to shelling out to `/bin/kill`.
- Keep test-only helpers and SQL in test modules, not production files.
