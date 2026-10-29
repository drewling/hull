# Progress: Autonomy

State 2026-10-25: in progress. Tayo's one-switch direction replaces the old A2 permission design in [Autonomy](../../../../docs/architecture/autonomy.md). Same slice, after slice 06. Work already in flight continues.

## Current state

The scoped real-model automatic-answer continuation proof passes using the signed Hull CLI, saved OAuth, and isolated scratch data. The 2026-10-25 Luna run repeats the #548 continuation claim only: it confirms the auto-answered work resumed and a real provider reply was persisted. The Runtime's default seat prompt now carries only the contract's soft guidance, and old persisted copies of the former ask-first prompt are excluded from newly projected generation context. The broader away-period and real-app proof contract remains open. No Keychain or system dialog appeared during the proof.

## Built

- Store: presence history, away intervals and a bounded event-derived briefing with stable high-water pagination. These are storage/projection features, not proof that automatic decisions and the app flow work end to end.
- Store: automatic decision answers are admitted only while Away, checked in the same transaction that records the answer. Manual answers remain available in either mode.
- Runtime: presence and briefing facade. The complete no-approval app flow is not evidenced here.
- Store and Runtime: the validated owner journal can recover the most recent ended Away interval, including after a newer active interval begins. The app change adds a single sidebar control, durable status refresh, restart recovery and a paged event-reference view. The integrated app source compiled on 2026-10-29 at commit `0f3bd823` with `cargo fmt --all` and `scripts/cargo-gate cargo check -p hull-app`. It has not been exercised in the running app, strict/full App gates remain open, and the broader real-app acceptance is not proved.
- Runtime: a redacted per-run, per-attempt activity snapshot marks authorized tool dispatch and clears at invocation/run completion. It carries no tool name, arguments, result, path, or raw error. The transcript consumer and full event-record acceptance are still pending.
- Runtime: automatic ResolveBlock answers use the existing atomic answer transaction and wake path. A deterministic integration test proves an Away-mode automatic answer records its receipt and history, clears the blocker, then dispatches exactly one continuation that records the provider response.
- Runtime: a signed Hull CLI integration proof seeds an Away-mode automatic ResolveBlock answer and queued continuation in isolated scratch data, then verifies a saved-OAuth Luna low response in the persisted transcript. Captured response: “Hi! What can I help you with?” This proves the continuation path only, not the full away-period or real-app contract.
- Real-model evidence (2026-10-25): the isolated Luna run in `~/.jcode/scratch/slice07-live/luna-away-proof.log` is the same automatic-answer continuation behavior covered by #548, not a new away-period acceptance. The CLI has no presence-set or briefing-read command, so no return-to-Present or return-briefing claim is made.
- Runtime: configured MCP tools pass their server-declared schemas through without the host-tool schema subset gate. Runtime retains project and catalog checks and sends MCP arguments as objects to the configured server; host tools keep their existing schema validation.
- Runtime: default seat instructions use the autonomy contract's soft guidance instead of the former consequence-based ask-first list. Only an exact, single-text-block builtin system message is treated as the old or current default; mixed system and user messages remain in new generation context. Transcript history remains unchanged. Shell, MCP, and project-root protections remain intact.

## Acceptance gaps

- The broader one-switch contract is not demonstrated end to end: configured MCP schema pass-through has local protocol-fixture coverage, but ordinary shell/MCP/project work without approval prompts, transcript completeness and the return briefing still need acceptance evidence.
- Transcript tool activity is not yet integrated or accepted in the running app; the Runtime snapshot only reports the awaited authorized dispatch boundary and does not prove remote server execution.
- The away switch, complete transcript record and return briefing have not received the recorded real-app proof. The CLI currently has no presence-set or briefing-read command, so the existing persisted continuation transcript cannot be followed through the return-to-Present/briefing path without an app or a purpose-built harness. Existing UI quality acceptance remains outstanding.
- The current briefing projection exposes event kind, project/task/decision/run IDs and artifact references, but not decision wording, answer basis or per-event timestamps. The app must keep those omissions explicit and cannot claim a complete narrative from this projection.

## Next, in order

1. Store and Runtime: use the existing decision-answer transaction and continuation path for automatic answers from the one autonomy switch. Retain receipts, answer history and run/human-control recovery. Remove the old taxonomy, hash-pinned approvals, per-class permission gates and policy/model/evaluation rechecks as autonomy permission gates. Evaluation remains quality evidence, not an unlock. **Implemented for automatic ResolveBlock answers; broader acceptance remains open.**
2. Runtime: shell and configured MCP dispatch remain ordinary tools with project-root, project-scope, owner, and cancellation checks. The obsolete default ask-first prompt is removed from new generation context. Verify ordinary shell/MCP/project work and transcript behavior in the recorded away-period acceptance; do not add a replacement approval gate.
3. App: one away switch in the sidebar footer and the event-linked return briefing per ia.md. Record messages, decisions and basis, tool activity/results, usage, failures and held actions in the existing transcript/history.
4. Record the existing away-period acceptance flow and compare the briefing with the event history. Leave SPEC boxes unchecked until the behavior is actually evidenced. No new gates or tests are added by this simplification.
