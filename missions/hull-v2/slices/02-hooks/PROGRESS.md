# Slice 02 progress

In progress, following V2 slice 01. Reconciled from [research #495](../../../../docs/research/hull-v2-hooks.md) against main. Hooks are ordinary automation, with no permission/reapproval feature or new gate.

## Step 1: configuration and recorded SessionStart

1. **Configuration and a recorded lifecycle hook.**
   - Implemented: user/project `hooks.json` and supported `.claude/settings.json` sources normalize into ordered command handlers with matcher, deduplication, timeout, and source diagnostics. Runtime runs SessionStart startup/resume handlers through the bounded owned process path, persists invocation/effect/result/context to the transcript, redacts sensitive output, and reports interrupted events without replaying uncertain effects. Shared host-runtime loading serves app and CLI.
   - Evidence: parser tests cover source order, duplicate suppression, malformed/unsupported entries, and valid-entry retention. Runtime journeys verify provider context, audit filtering, and that recorded SessionStart context is not replayed when a Runtime reopens. The Slice 02 QA change adds a real Runtime journey for a UserPromptSubmit veto, PreToolUse exit-2 denial, valid transformed project-write input, schema-invalid replacement rejection, transformed path-traversal rejection, and same-command UserPromptSubmit replay after Runtime restart. Hook output redaction also preserves the stdout/stderr delimiter when stderr is empty, with a regression check.
   - Remaining proof: verify configured host-runtime behavior through both app and CLI. No detached observer-only audit claim.

## Current: Step 3, PostToolUse and bounded Stop (partial)

3. **Post-effect feedback, compaction, bounded Stop and owned recovery.**
   - Implemented in this change: PostToolUse handlers run after a settled, persisted tool result and may add bounded feedback to the next provider request. Stop handlers can request at most one continuation using their authored bounded reason. Exit-2 output is preserved within the process output cap and redacted before persistence. Continuation reserves an existing tool-enabled turn round, carries forward the same token accounting and deadline, and is refused before the tools-off landing or when cancelled or out of turn budget.
   - Evidence: runtime tests verify PostToolUse feedback reaches the provider only after its tool result is recorded, Stop exit-2 output yields one continuation with the authored reason, missing reasons fail closed as diagnostics, and the turn-loop reservation respects finite and unlimited bounds.
   - Remaining: PreCompact behavior, complete recovery/cancel/control-fence proof, and shared app/CLI plus real-model acceptance. Do not mark the slice proof complete.

## Next, in order

4. **PreCompact and remaining event behavior.** Continue with the remaining lifecycle events and owned recovery, without replaying uncertain external effects. Save invocation identity/outcome through existing persistence before treating an interrupted event as retryable. Never reset the run to honor Stop.
   - Done check: timeout/cancel terminates owned work, restart shows interruption instead of rerunning an uncertain effect, config edits affect only the next event, and Stop cannot cross turn/cost/control/cancel limits. Show all six event contracts through public app/CLI paths, reusing worthwhile behavior checks and tiny real model evidence per AGENTS.md. Normal review/UI evidence applies, no new suite or gate.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Step 1 still needs app/CLI and restart acceptance evidence. The remaining five events, full recovery, and terminal behavior require implementation evidence. HTTP/prompt/agent hooks, extra vendor events, plugins and Jcode configuration import remain outside this slice.
