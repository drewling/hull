# Hull agent rules

Hull is a fast, light Rust + GPUI macOS app for teams of AI agents on one shared harness. `GOAL.md` defines capabilities, `DECISIONS.md` holds decisions, the [Hull roadmap board](https://github.com/orgs/drewling/projects/3) (`gh project item-list 3 --owner drewling`) says what to build next (Todo is the next release, Later is deferred work), and the [FigCraft files in this repo](docs/design/README.md) are the UI spec.

The owner wants good code and good UI, fast. Nothing of the owner's is off limits: use their accounts, credentials, Keychain, machine and files without asking, and commit, push and open PRs for Hull work without asking. Make routine decisions yourself. Use Sonnet, Haiku, Terra, or Luna subagents only where they save time, such as independent research or review, not one per item. Do not wait on approval, a review, a picture or another agent: if something truly blocks, say exactly what and take other work.

## Product and safety

- Hull chat, project leads and seats share one agent loop, tools, store and transcript. Agents manage the team; the only manual team control is provider/model per seat. Preserve accepted capabilities while simplifying.
- For every feature, check how Hull chat, leads and seats discover and use it. Reuse the shared tools and respect role and project boundaries. Put the shortest safe usage hint in the tool schema and details in the relevant on-demand guide under `crates/runtime/src/skills/`. Update stale advice in the same change. Verify from a fresh turn without giving the agent the steps. Keep feature tutorials out of default prompts.
- Beta keeps user data: schema 113 is frozen as the baseline, and any schema change needs a migration step in `crates/store/src/persistence.rs` plus the matching `current_schema.sql` update. A database from before the baseline is moved aside with a notice; one from a newer Hull is refused. A crash may lose the in-flight turn only; an interrupted run ends as Interrupted and never resumes itself.
- Away triage becomes Ready only after the exact successful post-tool hook; recheck Away and the decision at claim. Manual answers remain available.
- Never put secrets in commits, transcripts, logs or URLs. No tight retry loops; retry after any credential change or user action.
- Open agent-supplied URLs and paths on user action without a prompt. Strip control and bidi characters, allow only HTTP(S) browser links and refuse executables. References are learn-only; GPL code (openhuman, Zed app) is look-only.

## Code and UI

Describe the task in one sentence, then inspect the closest working interaction in Hull, its FigCraft source and the code that owns its behavior. Start from that. If it falls short, name the gap and change the shared behavior where it belongs. Keep genuinely different layouts local.

**Look for overengineering first.** When something in Hull is buggy, slow or stuck, first look for a rule, state, wait, retry or layer that causes it and does not need to exist. Delete it, and whatever only supports it, before adding a fix. Keep what protects user data, permissions, Stop and replies reaching whoever asked.

**Fix the owner, not the case.** Before changing a flow, list every way it starts and ends: the user, Hull chat, a lead, a seat, a routine, a wake and a restart, then finished, failed, stopped and waiting on a question. Check the change against each one. If the same decision is already made in several places, or the fix adds one more exception to it, move the decision to one place instead.

**Design the whole interaction.** Check what the user sees before they act, while it runs, when it succeeds, when it fails and when it is no longer relevant.

- Give one action one confirmation, near where the user is looking. It never moves the page or covers content, and it says what happens next.
- Show text only when it helps the user decide or act. Remove a line before restyling it.
- Anything that waits on the user goes away once it no longer matters.
- Repeated controls stay quieter than the content.

**Design source.** Use the figcraft-ui-ux skill and `docs/design/README.md`. For a new or changed layout, update `docs/design/product.figcraft` and commit the affected frames and previews before writing UI code. When the layout stays the same, or you only remove something, cite the existing frame and add any missing rule to the design notes. Never create a duplicate frame to satisfy the workflow. If the frame itself looks wrong at actual size, fix the frame and its uses before copying it.

**Review it running.** In the signed Dev build, use cua-driver or computer use to do the task as a user would, from where the user starts to the state after it ends. Check both themes, short and long content, alignment, spacing, contrast and wrapping. A matching screenshot cannot establish interaction quality. Report the shared behavior reused, any justified difference, and what you actually verified.

**Code.** Follow `docs/RUST.md`, including its invariants, and plan against `docs/architecture.md`. Use the least code that delivers the behavior the user expects. Before writing a lookup table, parser or platform adapter, check what Hull, its pinned dependencies and the OS already expose, and write only what is missing. Weigh a new dependency against the code and edge cases Hull would otherwise maintain. Delete the path a change replaces in the same PR and explain net additions. No layer, wrapper, trait or option without two real callers.

**Components.** Build UI from the shared components and `theme.rs` tokens. Glass is one shared primitive used only where FigCraft shows glass; everything else uses the shared solid surfaces. No fallbacks in beta: build one path and show the error when it fails, except where `GOAL.md` asks for a fallback. Controls need hover, pressed and focus states, keyboard paths and icon-only tooltips. Follow macOS conventions.

## Tests and delivery

- While iterating, run only the tests you touched: `scripts/test -E 'package(hull-store)'` or a narrower filter, one run per batch of edits. Run the full signed suite with `scripts/test` once before the PR when shared crates changed. Avoid workspace-wide `cargo check` while iterating because shared targets serialize worktrees. Never set `CARGO_TARGET_DIR` or make your own target folder. `scripts/test` and `scripts/ui-capture/dev.sh build` (branch Dev builds) use shared targets, and `scripts/prune-targets` keeps them bounded.
- Extend existing coverage first. Exercise the same behavior across inputs and seats in one scenario. Keep one-off checks for copy, individual assets and incidental variations local to verification. Each new test should catch a distinct behavior regression or costly silent failure. Remove overlapping cases and skip wiring tests. Drive Runtime APIs or view actions; no test-only production fields or `*_for_test` methods. Use `hull_runtime::testing::ScriptedProvider` and deterministic waits in automated tests. Check a change to agent behavior (prompts, guides, tools or the loop) with the owner's live provider in the signed Dev build as well.
- GPUI tests scroll with `simulate_event`, measure `debug_bounds` on a `debug_selector`, and mutate state through `window.update` with a live `VisualTestContext`. A new Runtime `ToolBackend` variant updates the exhaustive dispatch validator; check `supported_host_tool_schema` before adding JSON Schema keywords.
- Before push run `scripts/pre-push` (format, whitespace and changed design assets) and a focused check or test of what you touched. Merge once the PR's Checks pass. Say which checks you did not run.
- Name branches and title PRs as `CONTRIBUTING.md` says. Open focused conventional-commit PRs that say what was deleted. For ordinary work, squash-merge the PR yourself once the checks you ran pass, unless the owner asks you to stop at the PR. If main goes red, fix forward when small, otherwise revert.
- Build a release on one branch, `release/vX.Y.Z-…`, in one worktree: commit each item there, check it with one Dev build of that branch, open its single PR and leave it unmerged.
- When the owner says "release", follow `.claude/skills/release/SKILL.md`; it is the only way anything reaches the Releases page.
- Use worktrees under `~/.openrig/worktrees/`; delete merged branches and finished worktrees, keeping any unique work.

## Check before running

`cd` into the intended worktree and verify `git rev-parse --show-toplevel`; `git -C` and `CARGO_TARGET_DIR` do not select source. `cargo -p` takes package names such as `hull-store`; `hull-app` is binary-only. `gh api` takes a full `repos/OWNER/REPO/...` path. For FigCraft, use the `figcraft-ui-ux` skill and the [design workflow](docs/design/README.md). Work on the branch’s native file, review the rendered frames and commit the design with its previews. In a live session, edit, save and resolve threads there as the task requires. Bring the saved result back to the branch before handing it off. Git cannot merge `.figcraft` files: before pushing a design change, run the README's merge check and rebuild on `main`'s file if it moved; share a live file through a FigCraft branch.
