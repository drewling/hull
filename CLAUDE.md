@AGENTS.md

## Lessons

- Reuse Hull's existing shared Cargo targets and configured sccache; never clear the wrapper or create cold per-item targets without a diagnosed incompatibility.
- Never edit another worker's assigned worktree; coordinate a separate integration worktree first.
