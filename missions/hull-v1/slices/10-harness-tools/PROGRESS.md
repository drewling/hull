# Progress: Harness tools

State: in progress.

## Acceptance gaps

- Demonstrate the complete real-App and CLI flow for edit, search, directory mapping, compaction, loop-stop and truthful cache read/write counts. No real-cheap-model end-to-end acceptance is established.
- OpenRouter free tool-call proof (5 Nov 2026, `xingchen-agi/xing4.0-29b-a4b:free`): not run. The preserved proof scratch database has `user_version=55`, WAL mode, and zero `projects` rows. A read-only SQLite online backup opened with the compatible Runtime in 20 ms but still listed no projects; the existing capture shows “Loading project,” so the project and exact route were not confirmed in-app. No app was launched and no model request was made. This is not tool-call evidence.
- Real manual compaction (CLI, 3 Nov 2026, staging 9f51a28e8 with #1414, `hull` 15:44 CST, Haiku low, fresh scratch store, 11 turns with 1.5K filler): `/compact` returned a receipt covering 15 messages, a `manual-compaction-*` usage row was recorded (output 245, cache write 18,135), recall of a planted code passed with no HTTP 400, and the next request shrank from 35,370 tokens (cache read 32,932 plus write 2,434) to 18,589 (cache write 18,585, cache read 0 on the new prefix). Earlier runs on 57c5a6471 and ea7c4796f did not shrink or hit HTTP 400 (fixed by #1410 and #1414). Not run: the App path, restart resume, automatic compaction.
- Prove manual compaction and admitted checkpoint discovery/resume through App and CLI after restart. Crash-before-admission, cancellation/finalization races, non-Unix artifact privacy and cross-Runtime recovery remain open.
- Runtime regression coverage passes 8/8 in `context_compaction_runtime`: receipt replay keeps one transcript-backed summary, and the next request projects it once. Real App/CLI restart recovery remains open.
- The Runtime now has regression coverage for consecutive identical tool calls regardless of outcome, including successful repetitions and argument changes. The real-App/CLI loop-stop journey remains open.
- Prove the native App truncation warning and real-model flow. Source bounds and warning persistence do not prove recovery of an already admitted run.
- Prove native Retry interaction and real-provider continuation for a loop-interrupted run. Inbox acknowledgement alone does not resume work; the explicit Retry action must preserve the answer draft and exact command binding.
- App prompt Inspector acceptance is out of scope after its removal. Exact local per-layer token counts and separate tool/MCP schema counts remain unavailable; overrides currently affect context output, not generation.
- Saved-CWD dispatch and invalid-path focused tests pass on the separate dev target; the broader Runtime projection, root-containment, and generation/preview parity suite remains pending serialized QA.
- Complete system-prompt/context and prompt-cache requirements. Anthropic default ephemeral caching is wired, but the one-hour idle TTL, OpenAI cache key/retention, and complete app/CLI acceptance remain open. The Runtime and pricing code aggregates reported per-turn cache reads/writes, provider-aware hit rate, and current-catalog cache-read savings when both counters and prices are trustworthy; absent or legacy-ambiguous values are not zero. The `hull seat <id> usage` CLI that displayed this was removed, so nothing shows it today. GOAL #14 still requires hit rate and savings per seat: the surface is one muted line in the context ring tooltip, seat view and Hull chat (design spec #1770, ui-impl build). CLI evidence does not satisfy it.

## Next

1. Complete the real-cheap-model App/CLI harness journey, including restart and checkpoint recovery.
2. Close native Retry and truncation-warning proof; App prompt Inspector interaction proof is removed with the Inspector.
3. Finish truthful cache visibility and remaining prompt/context requirements, then complete slice review.
