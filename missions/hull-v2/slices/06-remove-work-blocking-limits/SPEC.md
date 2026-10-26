---
id: OPR.99.0.18.6
slice: 06-remove-work-blocking-limits
mission: hull-v2
status: planned
stage: planned
created: 2026-10-26
intent: "Let seats finish large and long-running work without hidden cutoffs."
depends_on: ["OPR.99.0.18.5"]
---

# Slice 06: Remove work-blocking limits

Hull is an unlimited agent harness. Remove product/work ceilings, not just raise them. Where runaway output, memory or process growth could hurt the machine, retain a very high configurable resource bound with visible outcomes. Reuse existing commands, receipts, events and configuration. No new table, crate or ask-first gate. Tayo's 2026-10-26 15:43 authorization permits assigned nonoverlapping work before B11 and the final docs sweep, following compaction design and unlimited-default verification in the queue. This spec is not proof of implementation.

## Observable requirements

1. **Large and long-running work completes, batch 1.** Shell has no implicit whole-command deadline or hard 24-hour rejection; cancellation and explicit user-selected deadlines remain. Remove route-count and fallback-count ceilings, validating each route and bounding configuration input resources instead. Read/edit/write/patch stream or chunk large inputs rather than reject them at 1 MiB or 8 MiB. Editing is separate from undo capture: snapshot failure cannot become a hidden edit ceiling, and unavailable undo is clearly reported without weakening atomic edit or replay behavior. Connection/provider-idle/hook timeouts are configurable, not immutable work ceilings. Long provider thinking without keepalives must not be mistaken for a dead run. No implicit 120-second route-set deadline or whole-run deadline; headless limits remain opt-in.
2. **History is never silently incomplete, batch 2.** Transcript, startup recovery, mission history, briefing and presence/evidence traverse cursor pages or resume from exact checkpoints. A partial result discloses `has_more`, the scanned range/high-water, omitted project scope and continuation. Former page/event/project ceilings cannot masquerade as complete recovery or history. Preserve consistent snapshot semantics and effect replay protection while continuing scans.
3. **Growing work remains reachable, batch 3.** Search pages with visible continuation and omitted scope instead of silently skipping large files, clipping matches or stopping at fixed file/result counts. Todos persist all items; nudges use a token-budgeted active set and a paged or summarized remainder, never silently just the first 12. Background shell queues with backpressure instead of rejecting task 129, supports per-task cancellation and bounded disk-backed output with read cursors and explicit gaps. Rosters, eligible-seat selection and authorized project contexts reach all records through continuation rather than arbitrary entity ceilings. Per-page byte budgets and very high configurable resource protection remain visible, not team-size caps.
4. **Authored workflows and accumulated context stay usable, batch 4.** Remove arbitrary skills/commands discovery and loading ceilings, registered subprocess fixed-duration/argument work limits, user-model import/evidence/proposal/rewrite work ceilings and unconditional 30-second voice stop. Chunk/page or summarize with visible remainder rather than discard authored work. Keep very high configurable process/input/output resource protection where exhaustion is possible. Voice stops on user action/cancellation or an explicitly selected resource limit, not a hidden work deadline. App and CLI use the same harness and credential handling.

## Bounds that stay

Keep web-fetch body/output caps, redirect hops, nesting-depth bounds, 50 undo rounds, bounded SSE and event payloads. Disclose truncation, output gaps, omitted scope and unavailable undo. Do not mistake a protocol/page size for a total work ceiling: large work needs continuation or chunking. Keep project-root checks, owner/run fencing, human takeover, cancellation and receipt/replay protection. Cost is visible, not capped. No new approval hold replaces a removed limit.

## Proof contract

- [ ] Batch 1: recorded shared-harness evidence changes a file beyond the former work ceilings, traverses more than four fallback candidates and more than 32 configured routes, and keeps long/quiet work alive until completion or explicit cancellation. Deadline and undo availability are honest.
- [ ] Batch 2: a history/recovery/briefing scan crosses former page/event/project boundaries and finishes, or returns an exact resumable partial scope without claiming unseen history or repeating effects.
- [ ] Batch 3: large search/todo/roster inputs reach their remainder; background work exceeds the former task ceiling through queueing, with cancel state and output cursors/gaps visible.
- [ ] Batch 4: authored workflows, subprocess input, user-model context and voice beyond former limits remain usable with honest resource outcomes and no new gate. Reuse worthwhile checks and existing SOP, not a new test suite.
