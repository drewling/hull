# Slice 02 progress

In progress, following V2 slice 01. Reconciled from [research #495](../../../../docs/research/hull-v2-hooks.md) against main. Hooks are ordinary automation, with no permission/reapproval feature or new gate.

## Step 1: configuration and recorded SessionStart

1. **Configuration and a recorded lifecycle hook.**
   - Implemented: user/project `hooks.json` and supported `.claude/settings.json` sources normalize into ordered command handlers with matcher, deduplication, timeout, and source diagnostics. Runtime runs SessionStart startup/resume handlers through the bounded owned process path, persists invocation/effect/result/context to the transcript, redacts sensitive output, and reports interrupted events without replaying uncertain effects. Shared host-runtime loading serves app and CLI.
   - Evidence: parser tests cover source order, duplicate suppression, malformed/unsupported entries, and valid-entry retention. Runtime journeys verify provider context, audit filtering, and that recorded SessionStart context is not replayed when a Runtime reopens. The Slice 02 QA coverage also verifies PostToolUse failure leaves the file written and result recorded, hook timeout, process-group cancellation, configuration snapshots per event, settled PreToolUse/PostToolUse/Stop restart behavior, Stop continuation turn bounds, cancellation and terminal harness shutdown, and CLI-visible UserPromptSubmit veto plus PreToolUse denial. The 8 Runtime hook tests and 2 CLI tests pass on the final QA code, as does strict all-target Clippy. The human-takeover Stop regression passes against #574. The full hull-runtime suite passed after that fix was merged and before the final fetch-deadline helper/test was added; all changed focused suites and strict all-target Clippy pass on the final QA code.
   - Remaining proof: verify configured host-runtime behavior through both app and CLI. No detached observer-only audit claim.

## Current: Step 3, PostToolUse and bounded Stop (partial)

3. **Post-effect feedback, bounded Stop and owned recovery (partial).**
   - Implemented in this change: PostToolUse handlers run after a settled, persisted tool result and may add bounded feedback to the next provider request. Stop handlers can request at most one continuation using their authored bounded reason. Exit-2 output is preserved within the process output cap and redacted before persistence. Continuation reserves an existing tool-enabled turn round, carries forward the same token accounting and deadline, and is refused before the tools-off landing or when cancelled or out of turn budget.
   - Evidence: runtime tests verify PostToolUse feedback reaches the provider only after its tool result is recorded, Stop exit-2 output yields one continuation with the authored reason, missing reasons fail closed as diagnostics, and the turn-loop reservation respects finite and unlimited bounds.
   - Real-model smoke (2026-10-25): the signed Hull CLI ran against isolated saved-OAuth data with Haiku 5.5, low effort and a 256-token cap. The persisted transcript recorded `hull_hook.UserPromptSubmitComplete: accepted` and a real assistant reply, `Hi! What can I help you with today?`. The test's paged transcript reader completed successfully. Log: `~/.jcode/scratch/slice07-live/haiku-hooks-retry-256.log`. This proves the configured UserPromptSubmit marker and provider reply reached the Store. It does not prove PreCompact or close the slice.
   - Remaining: complete recovery/cancel/control-fence proof and shared app/CLI acceptance. Do not mark the slice proof complete.

## Next, in order

4. **Deferred: PreCompact.** No context-compaction lifecycle exists in Hull Runtime, so PreCompact currently has no valid lifecycle point. Do not add a standalone compaction path to this slice. Still owed: define the PreCompact contract when a compaction lifecycle exists; complete recovery/cancel/control-fence proof; verify config edits affect only the next event; verify shared app/CLI behavior; and complete required tiny real-model acceptance when credentials are available. Never reset the run to honor Stop.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Step 1 still needs app/CLI acceptance evidence. Step 2 still needs PreToolUse veto and schema/path-transform acceptance evidence, plus UserPromptSubmit restart idempotence. Step 3 still needs complete recovery/cancel/control-fence proof and shared app/CLI acceptance. The real-model smoke is recorded above, but does not close these gaps. PreCompact remains an explicit open gap: there is no compaction lifecycle point; its contract is owed once such a lifecycle exists. HTTP/prompt/agent hooks, extra vendor events, plugins and Jcode configuration import remain outside this slice.
