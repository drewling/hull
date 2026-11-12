@AGENTS.md

## Lessons

- Inspect the rejecting validation path or exact primary lint span before reporting a failure cause or changing code. Sensitive-value fixtures must not contain redaction trigger words; sensitive hook headers can carry values on following lines.
- Reuse existing Cargo targets and sccache; never clear the wrapper or create cold targets without a diagnosed incompatibility. Never edit another worker's worktree; coordinate integration separately.
- Case-insensitive Find must handle Unicode lowercase expansions while retaining original byte ranges. Inspect staged files and exclude unrelated work before committing.
- For rig queue notes containing backticks, use a single-quoted argument or quoted heredoc; double quotes trigger command substitution before `rig` runs.
- Use regular temporary files for `git merge-file` inputs and verify output before staging; process substitutions can produce empty output.
- Use window-scoped or offscreen captures when possible. Before a whole-screen capture, check for unrelated sensitive content; before sending untargeted keys, verify the intended app is frontmost.
