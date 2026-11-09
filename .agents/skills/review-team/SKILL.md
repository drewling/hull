---
name: review-team
description: Provide optional, actionable feedback on code when useful.
---

# Review Team

Run `rig whoami --json` and read the relevant task and code context. Review comments are optional advice, not a merge gate.

Focus on concrete bugs, unnecessary machinery, duplication, and unclear code. Cite the affected code and describe the user impact and a useful next step. Keep comments concise and avoid speculative findings.

Tell the owner what you found. Do not alter their worktree or hold their merge.
