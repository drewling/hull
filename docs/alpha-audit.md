# Hull alpha: remaining work

The ordered list of what is left before alpha. `GOAL.md` defines the product, `DECISIONS.md` holds decisions, and the live FigCraft file "Hull · Product design" is the UI spec. Workstreams A to D are done and closed; older versions of this list are in Git history.

## Rules

1. Each task names the change and a done condition. Check current main first; delete what the change replaces, including tests that pin removed code.
2. Remove a task from this file in the PR that lands it. Note anything you did not observe in the PR; it never blocks landing.
3. UI follows live FigCraft through shared components and `theme.rs` tokens. Where the app and FigCraft disagree, FigCraft wins unless the task says otherwise.
4. Every simplification task should land net-negative in production lines. The invariants every change must keep are in `docs/RUST.md`.

## Remaining

- **E1. Light-mode focus rings.** Compared on the signed Dev build in dark and light, but light-mode focus rings were not checked.
