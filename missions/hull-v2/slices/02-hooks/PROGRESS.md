# Slice 02 progress

## Current state

User/project hook configuration, recorded SessionStart and Runtime-owned command execution are implemented. Prompt/pre-tool veto, post-tool feedback, bounded Stop continuation and automatic PreCompact have deterministic coverage. A tiny real CLI smoke proves a UserPromptSubmit marker reached the provider. Hook failures after settled effects do not undo or replay those effects.

## Open gaps

- Complete PreToolUse schema/path-transform and UserPromptSubmit restart-idempotence acceptance.
- Prove cancellation, human-control fences, uncertain recovery and cross-generation retry behavior end to end.
- Add distinct durable authority for manual PreCompact. Do not fabricate an active run or mutate a completed source.
- Demonstrate shared App/CLI behavior and one tiny real-model acceptance run. All SPEC proof boxes remain open; scripted tests and the CLI smoke are not slice acceptance.
