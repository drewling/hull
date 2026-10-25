# Slice 02 progress

In progress, following V2 slice 01. Reconciled from [research #495](../../../../docs/research/hull-v2-hooks.md) against main. Hooks are ordinary automation, with no permission/reapproval feature or new gate.

## Step 1: configuration and recorded SessionStart

1. **Configuration and a recorded lifecycle hook.**
   - Implemented: user/project `hooks.json` and supported `.claude/settings.json` sources normalize into ordered command handlers with matcher, deduplication, timeout, and source diagnostics. Runtime runs SessionStart startup/resume handlers through the bounded owned process path, persists invocation/effect/result/context to the transcript, redacts sensitive output, and reports interrupted events without replaying uncertain effects. Shared host-runtime loading serves app and CLI.
   - Evidence: parser tests cover source order, duplicate suppression, malformed/unsupported entries, and valid-entry retention. Runtime journeys verify provider context, audit filtering, and that recorded SessionStart context is not replayed when a Runtime reopens. The Slice 02 QA change adds a real Runtime journey for a UserPromptSubmit veto, PreToolUse exit-2 denial, valid transformed project-write input, schema-invalid replacement rejection, transformed path-traversal rejection, and same-command UserPromptSubmit replay after Runtime restart. Hook output redaction also preserves the stdout/stderr delimiter when stderr is empty, with a regression check.
   - Remaining proof: verify configured host-runtime behavior through both app and CLI. No detached observer-only audit claim.

## Current: Step 2, prompt and tool admission

2. **Prompt and tool lifecycle behavior.**
   - Implemented in this change: UserPromptSubmit can veto before any provider call or append bounded/redacted additional context; PreToolUse can deny before dispatch or replace tool input only after validation against the selected tool schema. Both use the existing bounded owned process and transcript/effect paths. PostToolUse remains for a later step.
   - Evidence: focused tests cover exit-2 prompt veto with zero provider requests, SessionStart restart/reopen behavior, and prompt/tool output contracts. Code path check confirms a prompt veto returns before `run_provider` and cannot meet the transient/rate-limit error requirement for route fallback.
   - Remaining: acceptance coverage for transformed tool input reaching native and configured MCP dispatch, and shared app/CLI journeys. Do not infer completion of the six-event contract.

## Next, in order

3. **Post-effect feedback, compaction, bounded Stop and owned recovery.**
   - Files: `crates/runtime/src/hooks.rs`, Generate/terminal handling in `crates/runtime/src/lib.rs`, existing `crates/core/src/context.rs` resume context, and existing process shutdown/cancellation implementation reused from `crates/runtime/src/tools.rs`.
   - Build: PreCompact keep/resume context and Stop continuation within the original remaining budget; timeout/default configuration, output bounds and recursion suppression. Save invocation identity/outcome through existing persistence before treating an interrupted event as retryable. Never replay an uncertain effect blindly or reset the run to honor Stop.
   - Done check: timeout/cancel terminates owned work, restart shows interruption instead of rerunning an uncertain effect, config edits affect only the next event, and Stop cannot cross turn/cost/control/cancel limits. Show all six event contracts through public app/CLI paths, reusing worthwhile behavior checks and tiny real model evidence per AGENTS.md. Normal review/UI evidence applies, no new suite or gate.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Step 1 still needs app/CLI and restart acceptance evidence. The remaining five events, full recovery, and terminal behavior require implementation evidence. HTTP/prompt/agent hooks, extra vendor events, plugins and Jcode configuration import remain outside this slice.
