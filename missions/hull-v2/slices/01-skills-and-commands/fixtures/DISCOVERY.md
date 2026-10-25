# Skill and command discovery fixture

These fixtures model the SPEC's project and user roots: discover skills from
`project/.agents/skills/`, `project/.claude/skills/`, and `user/.agents/skills/`,
indexing names and descriptions and loading bodies only when selected. Project
definitions shadow user definitions, and `.agents` takes precedence over
`.claude` within the same scope. `review-diff` exists in both project and user
scope, so use the project definition and report the user copy as the losing
source; the project `.agents` command also intentionally collides with the skill
shortcut, so the custom command wins and the skill source remains visible. The
`incomplete` project skill deliberately lacks `description`, so report its source
path while keeping valid entries usable. Discover prompt commands from
`project/.agents/commands/` and legacy `project/.claude/commands/`, expanding
`$ARGUMENTS`, positional `$1` to `$n`, and `@file` references as labeled prompt
context; built-ins still win over custom commands.