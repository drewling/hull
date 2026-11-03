# Slice 02 progress

## Current state

User/project hook configuration, recorded SessionStart and Runtime-owned command execution are implemented. Prompt/pre-tool veto, post-tool feedback, bounded Stop continuation and automatic PreCompact have deterministic coverage. The headless CLI test `pipe_cli_dispatches_pre_tool_use_replacement_input` now proves a valid PreToolUse path/content replacement reaches the actual file dispatch, writing the transformed path and leaving the original untouched. A successful low-effort Claude Haiku 5.5 CLI smoke (`hi` → `HOOK_OK`) verified that UserPromptSubmit context reached the provider in an isolated scratch project. These are supporting evidence, not slice acceptance. Hook failures after settled effects do not undo or replay those effects.

## Open gaps

- Complete UserPromptSubmit restart-idempotence and broader App/CLI acceptance. The headless test covers a valid PreToolUse replacement reaching actual file dispatch, but not the full schema/path-transform proof.
- Prove cancellation, human-control fences, uncertain recovery and cross-generation retry behavior end to end.
- Add distinct durable authority for manual PreCompact. Do not fabricate an active run or mutate a completed source.
- Demonstrate shared App/CLI behavior and complete slice acceptance. The low-effort real-model CLI smoke is supporting evidence only; all SPEC proof boxes remain open.

CLI real-model run (3 Nov 2026, staging `b59108dd0`, Haiku low, scratch store): a project `hooks.json` `UserPromptSubmit` hook exiting 2 vetoed the prompt with no model reply, and the transcript recorded the hook call, `process_exit_2` and `vetoed`. A `PreToolUse` hook matching `project.write_file` and exiting 2 denied the tool, the file was not created, and the model reported the block honestly. The matcher is an exact tool name, so `write_file` alone does not match. Not run: app path, timeout and failing-hook rerun, Stop, PreCompact. Boxes stay open.

