# Slice 02 progress

## Current state

User/project hook configuration, recorded SessionStart and Runtime-owned command execution are implemented. Prompt/pre-tool veto, post-tool feedback, bounded Stop continuation and automatic PreCompact have deterministic coverage. The headless CLI test `pipe_cli_dispatches_pre_tool_use_replacement_input` now proves a valid PreToolUse path/content replacement reaches the actual file dispatch, writing the transformed path and leaving the original untouched. A successful low-effort Claude Haiku 5.5 CLI smoke (`hi` → `HOOK_OK`) verified that UserPromptSubmit context reached the provider in an isolated scratch project. These are supporting evidence, not slice acceptance. Hook failures after settled effects do not undo or replay those effects.

Unsupported SessionStart matcher groups outside `startup` and `resume` remain ignored, but no longer create a repeated System diagnostic on each run. The SessionStart Runtime test verifies the unsupported handler is not executed and the warning is absent from the provider transcript; other configuration diagnostics remain covered.

Transcript display-only follow-up: persisted `hull_hook.*` tool calls, recognized hook diagnostics and lifecycle events display as concise Hook rows. Stored Runtime messages remain unchanged. Slice 02 acceptance remains open.

## Open gaps

- Complete UserPromptSubmit restart-idempotence and broader App/CLI acceptance. The headless test covers a valid PreToolUse replacement reaching actual file dispatch, but not the full schema/path-transform proof.
- Prove cancellation, human-control fences, uncertain recovery and cross-generation retry behavior end to end.
- Add distinct durable authority for manual PreCompact. Do not fabricate an active run or mutate a completed source.
- Demonstrate shared App/CLI behavior and complete slice acceptance. The low-effort real-model CLI smoke is supporting evidence only; all SPEC proof boxes remain open.

CLI real-model run (3 Nov 2026, staging `b59108dd0`, Haiku low, scratch store): a project `hooks.json` `UserPromptSubmit` hook exiting 2 vetoed the prompt with no model reply, and the transcript recorded the hook call, `process_exit_2` and `vetoed`. A `PreToolUse` hook matching `project.write_file` and exiting 2 denied the tool, the file was not created, and the model reported the block honestly. The matcher is an exact tool name, so `write_file` alone does not match. Not run: app path, timeout and failing-hook rerun, Stop, PreCompact. Boxes stay open.

Second CLI run (3 Nov 2026, staging `ed4675167`, `hull` built 10:55 CST, Haiku low, scratch stores `smk32` and `smk33`, effects read from the store):
- A `PostToolUse` hook exiting 1 on `project.write_file`: the file `b.txt` was written (effect settled success), the hook effect settled `error` with `process_failed` and its stderr, and the hook ran once.
- A `PreToolUse` hook on `project.read_file` that sleeps with `timeout: 2` settled as `unknown`, "process timed out and its effect is not replayable". The model retried the read, so the hook ran 5 times (one per model attempt, never a rerun of one effect) until the repeat-block stop opened an Inbox decision. The read itself never ran.
- A `Stop` hook exiting 2 ran once and settled `error` `process_exit_2` with its stderr. It did not continue the run. Whether exit 2 should request one bounded continuation here is unproven.
- Manual `/compact` ran no `PreCompact` hook (no mark written) though a checkpoint was stored. This matches the open manual-PreCompact item above. Automatic PreCompact was not run.
- Not run: app path, cancellation. Boxes stay open.

Running App run (3 Nov 2026, staging `3166add37`, `hull-app` 16:48 CST, Haiku low, scratch store, project `hooks.json`): a `PreToolUse` hook exiting 2 on `project.write_file` ran once, the file was not created, no write effect was recorded and the transcript showed "Tool denied: tool use was blocked by a configured hook". The Lead explained the block honestly but said the error gave no reason, so the hook's stderr text does not reach the model. Not run in the App: Stop, PreCompact, failing or timed-out hooks. Boxes stay open.

Running App run (4 Nov 2026, `hull-app` 17:55 CST built from staging `de482552e`, Haiku low, scratch store `smk66`): a project `hooks.json` `PostToolUse` hook on `project.write_file` exiting 1 left `b.txt` written (effect settled success), the hook ran once and settled `error` with `process_failed` and its stderr. The App transcript showed the hook call, a "Tool error" row with the stderr text, and a "hook process did not exit successfully" diagnostic. Not shown in the App: timeout, Stop continuation, context hooks. No SPEC box ticked.

CLI real-model run (4 Nov 2026, `hull` built 19:26 CST from staging `3ede33c98`, Haiku low, scratch stores `smk69` and `smk70`): a project `UserPromptSubmit` hook returning `additionalContext` put "Context from UserPromptSubmit hooks" in the transcript and the model answered with the hook-supplied word. A `Stop` hook exiting 2 with `hookSpecificOutput` decision `continue` and a reason ran twice (continue, then complete): the transcript shows "Stop hook requested one bounded continuation" and the reply gained the requested word. A Stop hook that exits 2 with only stderr text correctly gives the visible diagnostic "Stop hook output was not valid JSON" and no continuation. Gaps: (1) hook output lines containing the words token, secret or password are replaced with "[redacted sensitive hook output]", and a context hook whose line said "secret project codeword" lost its whole context and the prompt failed with "configured pre-dispatch hook failed" and no reason shown; (2) the next send on that seat failed with "project startup has unresolved durable work and requires reconciliation" until inspected. No SPEC box ticked: App path, cancellation and manual PreCompact remain open.

Follow-up (4 Nov 2026, `fix/hook-semantics-context-20261104`): SessionStart `additionalContext` now remains intact in provider input, while the App transcript display copy redacts sensitive lines. Runtime hook regressions (13 passed) and the App transcript regression (1 passed) cover empty stdout, invalid JSON failure finalization, provider context and display-only redaction. Full App/CLI acceptance, cancellation and manual PreCompact remain open.

Open question (4 Nov 2026): in the second CLI run above, a timed-out `PreToolUse` hook made the model retry the read and the hook ran five times before the repeat-block Inbox decision. product-partner recommends fail-fast (block once with a clear message, and return the same blocked result to identical retries in the run without respawning the hook). That recommendation comes from reading the notes, not a run. No change until the intended semantics and a reproducible issue are settled.

Running App run (5 Nov 2026, CI-built shared dev `hull-app` with source stamp `7e8b3400`, older than staging `82d9842b2` and without #1735, Haiku low, offscreen capture on scratch store copies):
- A `Stop` hook exiting 2 with valid `continue` JSON ran, the transcript showed "Stop hook requested one bounded continuation" with the reason, the model continued once, the second Stop run exited 0 and the run ended. This binary also showed raw "Tool error: exit_status: Some(2) stdout: ..." rows. That display is not claimed fixed or current.
- A `PreToolUse` hook on `project.read_file` with `timeout: 2` that sleeps 6 ran twice, the tool was never dispatched, and the row read "PreToolUse hook failed: hook process did not exit successfully; tool was not dispatched", with no mention of a timeout. The CLI's five retries did not appear. The target file did not exist, so what a successful read would show is unproven.
- Not run: cancel during a hook and human-control fences. The 7e8b3400 binary does not prove current staging display. Boxes stay open.
