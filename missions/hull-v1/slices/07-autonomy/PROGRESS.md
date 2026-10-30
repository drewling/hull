# Progress: Autonomy

State 2026-10-25: in progress. Tayo's one-switch direction replaces the old A2 permission design in [Autonomy](../../../../docs/architecture/autonomy.md). Same slice, after slice 06. Work already in flight continues.

## Current state

The scoped real-model automatic-answer continuation proof passes using the signed Hull CLI, saved OAuth, and isolated scratch data. The 2026-10-25 Luna run repeats the #548 continuation claim only: it confirms the auto-answered work resumed and a real provider reply was persisted. The Runtime's default seat prompt now carries only the contract's soft guidance, and old persisted copies of the former ask-first prompt are excluded from newly projected generation context. The broader away-period and real-app proof contract remains open. No Keychain or system dialog appeared during the proof.

## Built

- Store: presence history, away intervals and a bounded event-derived briefing with stable high-water pagination. These are storage/projection features, not proof that automatic decisions and the app flow work end to end.
- Store: automatic decision answers are admitted only while Away, checked in the same transaction that records the answer. Manual answers remain available in either mode.
- Runtime: presence and briefing facade. The complete no-approval app flow is not evidenced here.
- Runtime/App: a redacted per-run, per-attempt activity snapshot marks authorized tool dispatch and clears at invocation/run completion. The transcript shows a live tool-activity indicator. It carries no tool name, arguments, result, path, or raw error and is not a complete durable event record.
- Runtime: automatic ResolveBlock answers use the existing atomic answer transaction and wake path. A deterministic integration test proves an Away-mode automatic answer records its receipt and history, clears the blocker, then dispatches exactly one continuation that records the provider response.
- Runtime: a signed Hull CLI integration proof seeds an Away-mode automatic ResolveBlock answer and queued continuation in isolated scratch data, then verifies a saved-OAuth Luna low response in the persisted transcript. Captured response: “Hi! What can I help you with?” This proves the continuation path only, not the full away-period or real-app contract.
- Real-model evidence (2026-10-25): the isolated Luna run in `~/.jcode/scratch/slice07-live/luna-away-proof.log` is the same automatic-answer continuation behavior covered by #548, not a new away-period acceptance. The CLI has no presence-set or briefing-read command, so no return-to-Present or return-briefing claim is made.
- Runtime: configured MCP tools pass their server-declared schemas through without the host-tool schema subset gate. Runtime retains project and catalog checks and sends MCP arguments as objects to the configured server; host tools keep their existing schema validation.
- Runtime: default seat instructions use the autonomy contract's soft guidance instead of the former consequence-based ask-first list. Only an exact, single-text-block builtin system message is treated as the old or current default; mixed system and user messages remain in new generation context. Transcript history remains unchanged. Shell, MCP, and project-root protections remain intact.

## Acceptance gaps

- The broader one-switch contract is not demonstrated end to end: configured MCP schema pass-through has local protocol-fixture coverage, but ordinary shell/MCP/project work without approval prompts, transcript completeness and the return briefing still need acceptance evidence.
- The transcript's live tool-activity indicator is integrated, but a complete durable tool activity and result record and its running-app acceptance remain open. The Runtime snapshot reports the awaited authorized dispatch boundary and does not prove remote server execution.
- The away switch, complete transcript record and return briefing have not received the recorded real-app proof. The CLI currently has no presence-set or briefing-read command, so the existing persisted continuation transcript cannot be followed through the return-to-Present/briefing path without an app or a purpose-built harness. Existing UI quality acceptance remains outstanding.

## Label-free frontier, source audit 2026-10-30

Based on origin/main `436d9a99`. Owners below are existing owners or recommendations, not new assignments. These are follow-ons to the existing proof contract, not additional gates.

1. **Away switch and return briefing are not wired in the App on this main revision.** Existing owner: core-app-split, `qitem-20261029141820-8b701952`. First step: connect the existing Runtime presence and briefing APIs to the sidebar and return flow, preserving the ended interval and showing loading, failure and incomplete pages honestly. Coordinate sidebar ownership. Store pagination alone does not prove the user journey.
2. **Briefing can call an assignment close whole-work completion and lacks useful historical detail.** `crates/store/src/briefing/projection.rs` maps `QueueItemClosed` with Completed to `WorkCompleted`, though that closes one obligation. Existing owner: core-store-split, `qitem-20261029210834-9ebbb94cae7c6880`, coordinated with core-app-split and #800. First step: keep this assignment-scoped in the consumer and extend the bounded projection with authorized historical actor, time and task context only where recorded. Do not infer task completion or acceptance.
3. **Tool activity is not a complete durable transcript record.** Current App subscribes to Runtime's redacted live activity and renders “Using a tool…”. This does not establish recorded tool calls, results, failures or uncertain remote effects. Existing owner: core-runtime-split, `qitem-20261030031242-62c00861`. First step: implement the existing coordinated activity contract against the actual Store/Runtime/App boundary, distinguishing dispatch from observed outcome and retaining redaction.
4. **The recorded away-period proof is still open.** The existing real-provider CLI result proves only automatic-answer continuation, not the switch, ordinary shell/MCP work, complete transcript and event-linked return briefing. Proposed owner: core-qa with core-app-split and designer after their existing implementations land. First step: reuse an isolated fixture to compare a recorded away interval, automatic answer and continuation, tool results, waiting work and return briefing against the same event history. Preserve the existing real-app and designer acceptance requirements, do not substitute scripted evidence for real-model proof or introduce another gate. Core-impl already owns CLI presence and briefing commands in `qitem-20261030030154-5ad01369ae38fe45`; those are useful support, not proof of the desktop flow.

## Next, in order

1. Store and Runtime: use the existing decision-answer transaction and continuation path for automatic answers from the one autonomy switch. Retain receipts, answer history and run/human-control recovery. Remove the old taxonomy, hash-pinned approvals, per-class permission gates and policy/model/evaluation rechecks as autonomy permission gates. Evaluation remains quality evidence, not an unlock. **Implemented for automatic ResolveBlock answers; broader acceptance remains open.**
2. Runtime: shell and configured MCP dispatch remain ordinary tools with project-root, project-scope, owner, and cancellation checks. The obsolete default ask-first prompt is removed from new generation context. Verify ordinary shell/MCP/project work and transcript behavior in the recorded away-period acceptance; do not add a replacement approval gate.
3. App: one away switch in the sidebar footer and the event-linked return briefing per ia.md. Record messages, decisions and basis, tool activity/results, usage, failures and held actions in the existing transcript/history.
4. Record the existing away-period acceptance flow and compare the briefing with the event history. Leave SPEC boxes unchecked until the behavior is actually evidenced. No new gates or tests are added by this simplification.
