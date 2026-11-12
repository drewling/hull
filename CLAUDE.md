@AGENTS.md

## Lessons
- Preserve large-file patch capability when enforcing read-before-edit; paged reads must remain usable.
- Verify whether multi-file writes roll back before describing them as group-atomic.
- Reuse Hull's existing shared Cargo targets and configured sccache; never clear the wrapper or create cold per-item targets without a diagnosed incompatibility. Never edit another worker's assigned worktree; coordinate a separate integration worktree first.
- For rig queue notes containing backticks, use a single-quoted argument or quoted heredoc; double quotes trigger command substitution before `rig` runs.
