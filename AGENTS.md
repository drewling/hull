# Hull agent guide

Hull is a fast, lightweight desktop app, fully in Rust (GPUI), for running teams of AI agents. Build an app, not documents.

## Where things are

- `GOAL.md` is the source of truth. `PRODUCT.md` is the product shape.
- The mission is `missions/hull-v1`. It has 8 slices under `missions/hull-v1/slices`, each with a `SPEC.md` and `PLAN.md`: 01 research and spec, 02 architecture, 03 foundation, 04 UI and seat view, 05 doing the work, 06 user model, 07 autonomy, 08 voice.
- Design contracts for unbuilt items live in `docs/design`. Conventions live in `docs/CONVENTIONS.md`. Decisions live in `DECISIONS.md`.
- Code is in `crates/`. The app is `crates/app`.

## Quality bar

Hull matches Zed and Zeron quality. Zed is the bar for general chrome and Zeron for agent surfaces. Every screen and flow a slice touches is checked by running the signed release build next to them, and the designer owns that judgement. A slice is not accepted without it.

## Reference apps

Ten reference apps are cloned locally in `~/.openrig/workspace/reference`: zed, zeron, gpui-component, hummingbird, tty7, arbor, zedis, sonora, waku and runner. Before building any UI piece, read how they build it, then write our own code to that standard. Learn from them only. Do not import or copy them. The exception is that gpui-component and gpui-kit are our UI library and are normal dependencies. Name the files you learned from in the PR body.

## Gates and flow

- fmt, clippy with warnings denied, and tests must pass. Use `docs/scripts/cargo-gate` with the pinned stable Rust, one heavy build at a time.
- One reviewer OK, then merge. Never force-push and never rebase. Merge `origin/main` into your branch.
- Work in a git worktree under `.worktrees/`, not the shared checkout. Remove the worktree and branch after merge.

## Docs balance

About 5 to 10 percent of effort goes to docs and the rest to app code. Each code PR ticks its own slice `PLAN.md` line and adds any new item it finds. There are no separate status, grade or proof PRs. Short design notes are fine when they save a wrong build, and they ship with the code. Keep proof images and grade records out of git.

## Rules

- Delete outright. Never move things to backup or archive folders or `.bak` files. Git history is the backup.
- No em dashes in docs or UI copy. Plain wording.
- Never print or commit keys or tokens.
- Follow `docs/CONVENTIONS.md`: clean as you go, latest stable crates with a reason, no fallback clauses in specs or plans.
