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

After slice 01. Implement the bounded command-hook subset in [GOAL-V2](../../../../GOAL-V2.md#02-hooks), under the one-switch autonomy contract. Hooks are ordinary authored automation, not an approval or reapproval system.

## Observable requirements

1. **One effective configuration.** Normalize user/project `hooks.json` and the supported `.claude/settings.json` section into ordered command handlers. Show source and order, deduplicate imported definitions, and diagnose malformed or unsupported entries. A changed configuration applies to the next event, not an event already in progress.
2. **Six lifecycle events.** Support `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact` and `Stop` with the event-specific behavior in GOAL-V2. Inputs identify the session, project root, event and applicable prompt/tool/result. Pre-tool replacement input is schema-validated before dispatch. Stop continuation carries an authored reason and uses existing limits.
3. **Report outcomes truthfully.** Accept only supported output. Exit 2 blocks only an action still preventable for that event, or requests bounded Stop continuation. Errors, malformed output and timeouts remain visible. A post-effect failure cannot undo the effect, and a hook result never claims an external effect succeeded when it did not.
4. **Persist and own execution.** Use existing Runtime effect and transcript paths. Record invocation identity, source, bounded output and applied result with credentials redacted. Respect existing process ownership, cancellation and configurable timeout. Do not recursively run hooks, duplicate side effects on retry, blindly replay uncertain effects after restart, or bypass root, owner, human-control or terminal harness fences.
5. **Share app and CLI semantics.** A Stop hook may continue only within existing configured headless limits. Unattended work remains unlimited by default. Hooks cannot reset counters, revive a terminal run or defeat cancellation or human takeover.

**Timed-out pre-tool retry decision:** If a `PreToolUse` hook times out, do not dispatch the tool. Show the timeout and tell the model the action was blocked. Within that run, an identical tool request under the same effective hook configuration returns the same blocked result without spawning the timed-out hook again. A different request or a later run is a new event; configuration changes apply to the next event. Do not present a timed-out hook as a successful veto or assume its side effects did not occur. This is intended behavior, not evidence that it is implemented.

## Proof contract

- [x] Core hook behavior. Context hooks and prompt/pre-tool veto work through app and CLI, with prevented work undispatched and results recorded. Separate App and CLI runs recorded context and prompt veto on 6 Nov, and pre-tool veto with the write prevented in earlier runs. See PROGRESS for each run and its limits. This does not close the failure/recovery or Stop boxes below.
- [ ] OPEN (claimed: product-partner, running-app proof of invalid output, config change, restart): a failing or timed-out hook shows an error and never reruns the effect. Drop the restart-uncertainty matrix. Post-effect failures leave settled effects intact. Invalid output, timeout, cancellation, configuration changes and uncertain restart outcomes are visible without duplicate execution.
- [ ] OPEN: one line, already cheap. Stop respects existing terminal limits and shared app/CLI semantics. Use normal checks and review, with no new gate or mandatory test suite.
