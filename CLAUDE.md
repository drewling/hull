@AGENTS.md

## Lessons

- Inspect the rejecting validation path before reporting the cause of a tool registration failure.
- Reuse Hull's existing shared Cargo targets and configured sccache; never clear the wrapper or create cold per-item targets without a diagnosed incompatibility. Never edit another worker's assigned worktree; coordinate a separate integration worktree first.
- Case-insensitive Find must handle Unicode lowercase expansions while retaining original byte ranges. Inspect the staged file list and exclude unrelated in-progress tests before committing.
- Check the exact primary span before assigning a lint diagnostic to an argument.
