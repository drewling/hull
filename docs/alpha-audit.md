# Hull alpha: remaining work

The ordered list of what is left before alpha. `GOAL.md` defines the product, `DECISIONS.md` holds decisions, and the live FigCraft file "Hull · Product design" is the UI spec. Workstreams A to D are done and closed; older versions of this list are in Git history.

## Rules

1. Each task names the change and a done condition. Check current main first; delete what the change replaces, including tests that pin removed code.
2. Remove a task from this file in the PR that lands it. Note anything you did not observe in the PR; it never blocks landing. The owner's real accounts are available for verification at any time.
3. UI follows live FigCraft through shared components and `theme.rs` tokens. Where the app and FigCraft disagree, FigCraft wins unless the task says otherwise.
4. Every simplification task should land net-negative in production lines. The invariants every change must keep are in `docs/RUST.md`.

## Remaining

- **E1. Light-mode focus rings.** Compared on the signed Dev build in dark and light, but light-mode focus rings were not checked.
- **E3. Release smoke test.** The real-model smoke passes for OpenAI (`openai_siwc`) and Anthropic (`anthropic_subscription_oauth`) on the owner's sign-ins. Still to run: MCP tools over stdio on a real seat (the `hull-mcp` protocol tests pass) and Granola OAuth.
- **#6369 hide the root row for empty project trees.** Its new test `seat_view::file_tree::tests::empty_project_root_stays_out_of_tree_navigation` is not deterministic (work on a Tokio thread during a GPUI test). Rebase, make it deterministic or delete it if it pins behaviour the PR removes on purpose, then squash-merge.
