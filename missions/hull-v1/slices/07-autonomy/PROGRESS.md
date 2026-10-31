# Progress: Autonomy

State 2026-10-25: in progress. Tayo's one-switch direction replaces the old A2 permission design in [Autonomy](../../../../docs/architecture/autonomy.md). Same slice, after slice 06. Work already in flight continues.

## Current state

The scoped real-model automatic-answer continuation proof passes using the signed Hull CLI, saved OAuth, and isolated scratch data. The 2026-10-25 Luna run repeats the #548 continuation claim only: it confirms the auto-answered work resumed and a real provider reply was persisted. The Runtime's default seat prompt now carries only the contract's soft guidance, and old persisted copies of the former ask-first prompt are excluded from newly projected generation context. The broader away-period and real-app proof contract remains open. No Keychain or system dialog appeared during the proof.

## Built

- Store: presence history, away intervals and a bounded event-derived briefing with stable high-water pagination. These are storage/projection features, not proof that automatic decisions and the app flow work end to end.
- Store: automatic decision answers are admitted only while Away, checked in the same transaction that records the answer. Manual answers remain available in either mode.
- Runtime: presence and briefing facade. The complete no-approval app flow is not evidenced here.
- Runtime: a redacted per-run, per-attempt activity snapshot marks authorized tool dispatch and clears at invocation/run completion. It carries no tool name, arguments, result, path, or raw error. The transcript consumer and full event-record acceptance are still pending.
- Runtime: automatic ResolveBlock answers use the existing atomic answer transaction and wake path. A deterministic integration test proves an Away-mode automatic answer records its receipt and history, clears the blocker, then dispatches exactly one continuation that records the provider response.
- Runtime: a signed Hull CLI integration proof seeds an Away-mode automatic ResolveBlock answer and queued continuation in isolated scratch data, then verifies a saved-OAuth Luna low response in the persisted transcript. Captured response: “Hi! What can I help you with?” This proves the continuation path only, not the full away-period or real-app contract.
- Real-model evidence (2026-10-25): the isolated Luna run in `~/.jcode/scratch/slice07-live/luna-away-proof.log` is the same automatic-answer continuation behavior covered by #548, not a new away-period acceptance. At the time of that run the CLI had no presence-set or briefing-read command, so no return-to-Present or return-briefing claim is made.
- Runtime: configured MCP tools pass their server-declared schemas through without the host-tool schema subset gate. Runtime retains project and catalog checks and sends MCP arguments as objects to the configured server; host tools keep their existing schema validation.
- Runtime: default seat instructions use the autonomy contract's soft guidance instead of the former consequence-based ask-first list. Only an exact, single-text-block builtin system message is treated as the old or current default; mixed system and user messages remain in new generation context. Transcript history remains unchanged. Shell, MCP, and project-root protections remain intact.
- App shell keyboard follow-up (2026-10-31): mounted GPUI tests with a populated roster reproduced Enter on focused Away Retry and Load more falling through to seat navigation. The shell now leaves Away main-content Enter with the focused control, while sidebar roster Enter still opens the seat. These fixture tests do not close the Runtime-backed real-App acceptance gap.

## Acceptance gaps

- Proof ownership check (2026-10-31): core-qa owns the recorded real-App Away journey after its current Slice 13 footprint work, and main-lead closes the slice. Store and Runtime own durable tool activity; UI1 owns App briefing integration. core-app-split completed the narrow CLI latest-returned-interval follow-up in #958; core-impl confirmed no CLI overlap, and core-runtime-split confirmed no overlap in `presence.rs` or its tests. The real-App journey depends on integrated activity and briefing paths. Tool activity contract `e42e8325` remains branch-only and is not proof of a complete transcript or briefing.

- The broader one-switch contract is not demonstrated end to end: configured MCP schema pass-through has local protocol-fixture coverage, but ordinary shell/MCP/project work without approval prompts, transcript completeness and the return briefing still need acceptance evidence. Keep project-root, project-scope, owner and cancellation checks without adding approval gates. The automatic-answer transaction and continuation path is implemented for ResolveBlock; retain receipts, answer history and run/human-control recovery. Broader acceptance and UI quality review remain open.
- The App displays the Runtime's redacted live tool-activity indicator, but a complete durable tool-call and result record and running-app acceptance remain open. The snapshot reports an authorized dispatch boundary and does not prove remote server execution.
- The CLI presence-set and briefing commands merged in #913, and the latest-returned-interval CLI read merged in #958. The CLI preserves the active interval while Away, reads the latest completed interval when Present, and returns a clear error when none has ended. Historical `cli_acceptance` evidence records 15/15 on 2026-10-31 for the CLI implementation head; this head-scoped CLI result does not establish the real-App journey or this post-merge Away candidate.
- The away switch, complete transcript record and return briefing still need real-app proof. In one recorded, isolated journey:
  - Set the app-wide switch to Away and verify its visible state. Give ordinary project work and a decision that can be answered on the user's behalf. Work, including ordinary shell and configured MCP use, proceeds without approval prompts while project-root checks remain in force.
  - Return to Present. Open the return briefing and verify it summarizes what happened, decisions made for the user and their recorded reasons, what is still waiting, and failures. Open a decision for review and use Undo only where it is actually available.
  - Do not automatically open the briefing on launch. On an actual Away to Present transition, open the latest briefing once when the interval contains recorded activity or waiting items. If there is nothing new, do not interrupt navigation; an explicit open shows an honest empty state.
  - Mark only the successfully displayed snapshot seen when the briefing is actually visible, not on fetch, launch or failed load. Events beyond that snapshot remain new. A load failure offers Retry and does not mark it seen.
  - Reopen the latest briefing through a discoverable action at the Away control or its menu, without losing the selected project, drafts or navigation. The app now provides a compact-rail reopen control and a wide-sidebar Briefing button when a briefing is available; verify state preservation in the recorded real-app journey.
  - Open the relevant seat transcript and compare it and the briefing with the recorded history: messages, decision and basis, tool activity and results, actual usage, failures and held actions must be represented honestly. Do not infer successful execution or invent missing details.
  - Record what was actually observed in the running app, including any failure or unavailable action. Neither the CLI acceptance nor the continuation proof establishes this journey or its UI quality acceptance.

## Next, in order

Work through the acceptance gaps above with their named owners. Keep SPEC boxes unchecked until the behavior is evidenced.
