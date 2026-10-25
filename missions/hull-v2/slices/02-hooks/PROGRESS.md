# Slice 02 progress

Planned, not started. Follows V2 slice 01. Reconciled from [research #495](../../../../docs/research/hull-v2-hooks.md) against main `79f9e576`. The lead assigns these capability handoffs in order. New paths below are proposed modules. Hooks are ordinary automation, with no permission/reapproval feature or new gate.

## Next, in order

1. **Configuration and a recorded lifecycle hook.**
   - Files: new `crates/runtime/src/hooks.rs`, shared loading in `crates/runtime/src/host_config.rs`, Runtime wiring in `crates/runtime/src/lib.rs`, existing `crates/runtime/src/tools.rs` process ownership, and transcript persistence via `crates/store/src/execution.rs` / `lib.rs`.
   - Build: normalize user/project command-handler configuration with explicit source/order, matchers and duplicates; implement SessionStart JSON stdin and bounded result/context recording. Reuse existing transcript event/storage contracts, adding a focused DTO only if needed. A process exit and the external effect are separate facts.
   - Done check: the same startup/resume event invokes one configured handler once in app and CLI, recorded source/process outcome/context survives restart, and bad/unsupported configuration reports its source without hiding valid entries. No detached observer-only audit claim.
2. **Prompt and tool lifecycle behavior.**
   - Files: `crates/runtime/src/hooks.rs`, admission/provider/tool loop in `crates/runtime/src/lib.rs`, native/MCP schemas in `crates/runtime/src/tools.rs` / `tool_schema.rs`, context assembly in `crates/core/src/context.rs`.
   - Build: UserPromptSubmit, PreToolUse and PostToolUse with explicit event/output contracts. Apply prompt/pre-tool veto before dispatch, validate replacement input against the selected schema and append labelled post-tool feedback without rolling back a recorded effect. Other exits/malformed JSON remain visible errors, not fabricated veto/success.
   - Done check: prompt/pre-tool exit 2 prevents dispatch, valid transformed input is the actual dispatched input, and post-effect error leaves the original result intact. Verify native and configured MCP matching through the same path. Existing credentials stay out of recorded output.
3. **Compaction, bounded Stop and owned recovery.**
   - Files: `crates/runtime/src/hooks.rs`, Generate/terminal handling in `crates/runtime/src/lib.rs`, existing `crates/core/src/context.rs` resume context, and existing process shutdown/cancellation implementation reused from `crates/runtime/src/tools.rs`.
   - Build: PreCompact keep/resume context and Stop continuation within the original remaining budget; timeout/default configuration, output bounds and recursion suppression. Save invocation identity/outcome through existing persistence before treating an interrupted event as retryable. Never replay an uncertain effect blindly or reset the run to honor Stop.
   - Done check: timeout/cancel terminates owned work, restart shows interruption instead of rerunning an uncertain effect, config edits affect only the next event, and Stop cannot cross turn/cost/control/cancel limits. Show all six event contracts through public app/CLI paths, reusing worthwhile behavior checks and tiny real model evidence per AGENTS.md. Normal review/UI evidence applies, no new suite or gate.

## Acceptance gaps

All SPEC proof boxes remain unchecked. Neither vendor's process hook output alone proves Hull's durable transcript contract. The six events, recovery and terminal behavior require implementation evidence. HTTP/prompt/agent hooks, extra vendor events, plugins and Jcode configuration import remain outside this slice.
