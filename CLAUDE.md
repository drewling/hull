@AGENTS.md

## Lessons

- Inspect the rejecting validation path or exact primary lint span before reporting a failure cause, assigning it to an argument, or changing code. Sensitive-value fixtures must not contain redaction trigger words; sensitive hook headers can carry values on following lines.
- Reuse Hull's existing shared Cargo targets and configured sccache; never clear the wrapper or create cold per-item targets without a diagnosed incompatibility. Never edit another worker's assigned worktree; coordinate a separate integration worktree first.
- Case-insensitive Find must handle Unicode lowercase expansions while retaining original byte ranges. Inspect the staged file list and exclude unrelated in-progress tests before committing.
