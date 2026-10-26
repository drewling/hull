---
id: OPR.99.0.18.2
slice: 02-hooks
mission: hull-v2
status: planned
stage: planned
created: 2026-10-24
intent: "Run authored lifecycle automation with honest event-specific results."
depends_on: ["OPR.99.0.18.1"]
---

# Slice 02: Hooks

After slice 01. Reconciled against main `79f9e576` and [merged research #495](../../../../docs/research/hull-v2-hooks.md) on 2026-10-25. Claude's stdin/settings hooks and Jcode's TOML/environment observer hooks are distinct surfaces. Hull implements the bounded command-hook subset below, not every vendor event or transport. [GOAL-V2](../../../../GOAL-V2.md#02-hooks) supplies the six events and defaults. Hooks are ordinary authored automation under one autonomy switch, recorded in the transcript, with no approval, reapproval or new permission gate.

## Observable requirements

1. **One effective command-hook configuration.** User/project `hooks.json` and the supported `.claude/settings.json` hooks section normalize to event, matcher and ordered command handlers. Show source/order, run duplicate imported handlers once and diagnose malformed or unsupported entries. Support command handlers only in this slice, not HTTP, prompt/agent hooks, plugins or Jcode TOML/environment compatibility. A config change applies to the next event, not one already running.
2. **Six explicit event contracts.** JSON stdin contains `session_id`, project `cwd`, `hook_event_name` and applicable prompt/tool/result fields. `SessionStart` adds startup/resume context; `UserPromptSubmit` can stop prompt admission or add context; `PreToolUse` can deny or return schema-validated replacement input before dispatch; `PostToolUse` adds feedback about the recorded result; `PreCompact` supplies keep/resume context; `Stop` can request continuation with a reason. Tool matchers apply to tool events; startup/resume and manual/auto matchers apply to their corresponding events. Unsupported event/output combinations are diagnostics, not invented compatibility.
3. **Honest process and event results.** Exit 0 accepts supported JSON/context, exit 2 blocks only prompt/pre-tool admission or requests bounded Stop continuation, and other exits/malformed output are visible errors. SessionStart, PostToolUse and PreCompact cannot retroactively veto an effect. No successful exit proves an external side effect succeeded. Record invocation identity, event/source, process outcome, bounded output and the applied context/decision in the durable transcript through existing Runtime/Store paths, with credentials redacted.
4. **Owned execution and recovery.** Commands use existing process ownership, configurable 60-second default timeout, bounded output and cancellation. No recursive hook execution, detached untracked child or blind replay of an uncertain external effect after restart. Retries reuse the invocation identity; interruption is explicit rather than fabricated success. Existing project-root/run/control protections remain, without per-action prompts for ordinary commands.
5. **Bounded continuation shared by app and CLI.** Unattended work is unlimited by default. Stop continuation respects any limit explicitly configured through the headless CLI, without inventing a default turn or cost cap, and cannot defeat cancellation, human takeover or a terminal harness stop. Do not reset counters or create a fresh wake to satisfy a hook. App and CLI expose the same configuration/result diagnostics. There are no consequence-based approval holds. Hook output cannot override project-root, run ownership or human-control protections.

## Proof contract

- [ ] A context hook and prompt/pre-tool veto are observed through app and CLI, with no prevented action dispatched and the applied result recorded.
- [ ] Post-effect errors leave actual effects intact; invalid output, timeout, cancellation, config changes and uncertain restart outcomes are visible without duplicate execution.
- [ ] A Stop continuation respects existing terminal limits and shared app/CLI semantics. Normal local checks/review and designer review for any UI apply, with no new gate or mandatory test suite.
