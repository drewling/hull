# Progress: Harness tools

State: in progress.

## Built

- Runtime prompt composition and `hull seat ID context` expose ordered instruction layers, source diagnostics and truncation. The App-only Context Inspector and its read-capacity adapter were removed. The Context Ring remains spec-only and was not implemented.
- Runtime hosts `project.edit`, `project.apply_patch`, `project.grep`, `project.glob` and `project.list_dir`. Edits require an exact read receipt; patches validate and stage all changes before writing. Project-root, symlink and output limits apply.
- Anthropic Messages requests opt into default ephemeral prompt caching. A local request-body test checks the cache control while preserving system and user content. The one-hour idle TTL and OpenAI cache-key/retention behaviors are not included in this change.
- Runtime/CLI Undo restores only unchanged Runtime-managed project files from retained before-images; conflicting paths remain untouched. Shell side effects are not undoable.
- Loop protection warns after repeated identical failures and blocks only the repeated call. Explicitly limited unattended runs receive one tools-off landing call, then stop resumably with a reason and Inbox item; ordinary interactive work remains unlimited.
- Automatic and manual compaction preserve durable transcript/tool-call lineage and use admitted checkpoints. Each checkpoint is checked against its source snapshot and owner fence before use; invalid artifacts are fenced and invalidated, with full retained history available for recompaction. Only a typed context-window rejection allows one safe retry before provider activity is published. Caller retry reuses the persisted command binding and reports uncertain provider-call outcomes honestly. CLI compaction releases its owner lease on completion, including failures, and saved retries reacquire a fresh fence; the `compact_retry_warns_when_no_receipt_does_not_prove_no_provider_call` acceptance test covers replay after failure. The Runtime regression also verifies that the next provider request uses the saved summary plus only the uncovered transcript tail, and that successful manual compaction persists usage. This is local fake-provider proof, not App/CLI restart acceptance.
- Project Home mission totals include Anthropic cache-read/cache-write tokens when both buckets are reported; OpenAI cached sub-buckets are not counted twice. Missing Anthropic cache buckets leave the full total unavailable while preserving the known input/output subtotal.
- Anthropic input-token preflight uses the provider count endpoint with the same serialized prompt and tools as generation; unsupported request content and malformed counts fail closed.
- `hull seat ID usage` reads bounded persisted usage without a provider call. Missing cache fields remain “Not reported”; cache metrics aggregate reported reads/writes, show a provider-aware hit rate, and estimate cache-read savings only when current catalog pricing and both cache counters are available. Ambiguous legacy reports are excluded rather than shown as zero; unavailable estimates say cost is not shown.
- PR #1092 adds bounded, allowlisted context to OpenAI stream failures without copying unknown provider messages. Provider library check passed; four independent local-fixture provider tests passed on integrated `79220e71`. No live model or Keychain run was made, and this does not establish the cause of the preserved Luna failure.
- Core/Store persist an optional project-relative working-directory preference per project/seat (schema v49), with exact membership checks, CAS set/clear, command replay and reopen persistence. Store does not resolve or inspect the filesystem.
- Runtime resolves a saved seat working-directory preference beneath the registered project root, loads project instruction files from each ancestor through the effective directory, and reports that directory in prompt preview and fresh generation context. `project_shell` re-resolves the owning seat's effective directory at dispatch and starts commands there, while rejecting stale or out-of-root preferences.
- Runtime exposes `project.set_working_directory` to agents. It validates project-relative paths against the canonical project root, replays authorized run commands before mutable filesystem validation, persists through Store's owner-fenced API, and includes the current CWD revision in preview and provider prompts.

## Acceptance gaps

- Demonstrate the complete real-App and CLI flow for edit, search, directory mapping, compaction, loop-stop and truthful cache read/write counts. No real-cheap-model end-to-end acceptance is established.
- Real manual compaction (CLI, 3 Nov 2026, staging 57c5a6471, `hull` 14:32 CST, Haiku low, scratch store, 11 turns with 1.5K filler): `/compact` returned a receipt covering 73 messages, a `manual-compaction-*` usage row was recorded (output 413, cache write 25,946), and recall of a planted code passed. Not met: the next request was not smaller (35,389 tokens against 35,366 before compacting), so the "summary plus uncovered tail" claim does not hold on the real CLI path. Filed to core-impl-2. Rerun after the fix. App path not run.
- Prove manual compaction and admitted checkpoint discovery/resume through App and CLI after restart. Crash-before-admission, cancellation/finalization races, non-Unix artifact privacy and cross-Runtime recovery remain open.
- Prove the native App truncation warning and real-model flow. Source bounds and warning persistence do not prove recovery of an already admitted run.
- Prove native Retry interaction and real-provider continuation for a loop-interrupted run. Inbox acknowledgement alone does not resume work; the explicit Retry action must preserve the answer draft and exact command binding.
- App prompt Inspector acceptance is out of scope after its removal. Exact local per-layer token counts and separate tool/MCP schema counts remain unavailable; overrides currently affect context output, not generation.
- Saved-CWD dispatch and invalid-path focused tests pass on the separate dev target; the broader Runtime projection, root-containment, and generation/preview parity suite remains pending serialized QA.
- Complete system-prompt/context and prompt-cache requirements. Anthropic default ephemeral caching is wired, but the one-hour idle TTL, OpenAI cache key/retention, and complete app/CLI acceptance remain open. Seat usage now aggregates reported per-turn cache reads/writes, provider-aware hit rate, and current-catalog cache-read savings when both counters and prices are trustworthy; absent or legacy-ambiguous values are not zero.

## Next

1. Complete the real-cheap-model App/CLI harness journey, including restart and checkpoint recovery.
2. Close native Retry and truncation-warning proof; App prompt Inspector interaction proof is removed with the Inspector.
3. Finish truthful cache visibility and remaining prompt/context requirements, then complete slice review.
