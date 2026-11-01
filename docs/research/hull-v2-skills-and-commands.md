# Skills and slash commands: Jcode and Claude Code

Research checked 2026-10-25. Jcode source links are pinned to [`7b7e4ec`](https://github.com/tayoonabule/jcode/tree/7b7e4ec7714641e43c188ad8b84ded73b95266f7).

- Claude discovers skill metadata and loads bodies on demand; Jcode reads full skill files into memory. Jcode resolves the longest registered `/name` and passes trailing text as arguments. These are different implementation choices, not shared compatibility guarantees.
- Hull's selected contract is in [GOAL-V2](../../GOAL-V2.md#01-skills-and-slash-commands) and the [Slice 01 SPEC](../../missions/hull-v2/slices/01-skills-and-commands/SPEC.md): metadata-first prompt indexing, explicit on-demand body loading, project-scoped discovery and deterministic invocation. Imported metadata does not grant permissions; the one-switch autonomy and existing root checks remain in force.

**Sources:** [Claude skills](https://code.claude.com/docs/en/skills) and [commands](https://code.claude.com/docs/en/commands); Jcode [`skill.rs`](https://github.com/tayoonabule/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-base/src/skill.rs) and [`invocation.rs`](https://github.com/tayoonabule/jcode/blob/7b7e4ec7714641e43c188ad8b84ded73b95266f7/crates/jcode-base/src/skill/invocation.rs).