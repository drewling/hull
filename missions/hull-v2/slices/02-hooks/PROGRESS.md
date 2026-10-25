# Slice 02 progress

In progress, following V2 slice 01. Reconciled from [research #495](../../../../docs/research/hull-v2-hooks.md) against main. Hooks are ordinary automation, with no permission/reapproval feature or new gate.

## Current: configuration and recorded SessionStart

1. **Configuration and a recorded lifecycle hook.**
   - Implemented: user/project `hooks.json` and supported `.claude/settings.json` sources normalize into ordered command handlers with matcher, deduplication, timeout, and source diagnostics. Runtime runs SessionStart startup/resume handlers through the bounded owned process path, persists invocation/effect/result/context to the transcript, redacts sensitive output, and reports interrupted events without replaying uncertain effects. Shared host-runtime loading serves app and CLI.
   - Evidence: parser tests cover source order, duplicate suppression, malformed/unsupported entries, and valid-entry retention. A Runtime journey verifies one process execution, applied context in the provider request, and internal audit records excluded from that request. Strict clippy and the full `hull-runtime` test suite pass.
   - Remaining proof: verify configured host-runtime behavior through both app and CLI, and prove recorded hook result/context survive Runtime restart. No detached observer-only audit claim.

## Next, in order

2. **Prompt and tool lifecycle behavior.**
   - Files: `crates/runtime/src/hooks.rs`, admission/provider/tool loop in `crates/runtime/src/lib.rs`, native/MCP schemas in `crates/runtime/src/tools.rs` / `tool_schema.rs`, context assembly in `crates/core/src/context.rs`.
   - Build: UserPromptSubmit, PreToolUse and PostToolUse with explicit event/output contracts. Apply prompt/pre-tool veto before dispatch, validate replacement input against the selected schema and append labelled post-tool feedback without rolling back a recorded effect. Other exits/malformed JSON remain visible errors, not fabricated veto/success.
   - Done check: prompt/pre-tool exit 2 prevents dispatch, valid transformed input is the actual dispatched input, and post-effect error leaves the original result intact. Verify native and configured MCP matching through the same path. Existing credentials stay out of recorded output.
3. **Compaction, bounded Stop and owned recovery.**
   - Files: `crates/runtime/src/hooks.rs`, Generate/terminal handling in `crates/runtime/src/lib.rs`, existing `crates/core/src/context.rs` resume context, and existing process shutdown/cancellation implementation reused from `crates/runtime/src/tools.rs`.
   - Build: PreCompact keep/resume context and Stop continuation within the original remaining budget; timeout/default configuration, output bounds and recursion suppression. Save invocation identity/outcome through existing persistence before treating an interrupted event as retryable. Never replay an uncertain effect blindly or reset the run to honor Stop.
   - Done check: timeout/cancel terminates owned work, restart shows interruption instead of rerunning an uncertain effect, config edits affect only the next event, and Stop cannot cross turn/cost/control/cancel limits. Show all six event contracts through public app/CLI paths, reusing worthwhile behavior checks and tiny real model evidence per AGENTS.md. Normal review/UI evidence applies, no new suite or gate.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Step 1 still needs app/CLI and restart acceptance evidence. The remaining five events, full recovery, and terminal behavior require implementation evidence. HTTP/prompt/agent hooks, extra vendor events, plugins and Jcode configuration import remain outside this slice.
