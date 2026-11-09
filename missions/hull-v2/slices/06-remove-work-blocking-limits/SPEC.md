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

Hull is an unlimited agent harness. Remove product work ceilings, not just raise them. Where output, memory or process growth can harm the machine, retain a very high configurable resource bound with visible outcomes. Reuse existing commands, receipts, events and configuration. No new table, crate or ask-first gate. This spec is not proof of implementation.

## Observable requirements

1. **Long work and large edits.** Shell has no implicit deadline or hard 24-hour rejection. Remove the 120-second route-set deadline and the four-fallback/32-route ceilings while validating routes and bounding config input. Stream/chunk read, edit, write and patch inputs instead of rejecting at 1 MiB or 8 MiB. Separate edit admission from undo capture: snapshot failure is visible, not a hidden edit ceiling, and cannot weaken atomic edits or replay safety. Make connection, provider-idle and hook timeouts configurable. Quiet provider thinking is not a dead run. Headless limits remain opt-in.
   First shippable cut: provider routes can set a positive connection-establishment timeout; omitted values use the 10-second default.
2. **Complete history and recovery.** Continue transcript, startup recovery, mission, briefing and presence scans where possible. The former 100-page, 10,000-event, 100,000-event and project/page ceilings cannot masquerade as complete history. If a scan stops, disclose the scanned and omitted scope and any established high-water without claiming unseen history. Return a continuation only when it is safe; an exact resumable partial result is not required. Preserve snapshot consistency, ownership and effect replay protection.
   First shippable cut: read every authorized carry-in and in-interval briefing event through the interval high-water in one call. Keep the separate evidence-size limit; add no event-payload cutoff, partial-result state, or continuation cursor.
3. **Reach all growing work.** Search continues beyond fixed file, result, line or buffer counts and reports continuation. Persist all todos; nudge a budgeted active set and expose the remainder instead of stopping at 12. Queue background work beyond task 128 with backpressure, per-task cancellation, bounded disk-backed output, read cursors and explicit gaps. Continue rosters, eligible-seat and authorized-project traversal beyond arbitrary entity caps. A 500-record page or 20,000-entry scan window is not a total cap.
4. **Keep authored workflows and voice usable.** Remove fixed skill/command discovery or loading, registered subprocess duration/argument, user-model import/evidence/proposal/rewrite, and unconditional 30-second voice ceilings. Page, chunk or summarize with visible remainder. Voice stops on user action, cancellation or an explicitly selected resource limit. App and CLI use the same harness and credential handling.
5. **Preserve safety.** Retain web-fetch body/output and redirect bounds, nesting-depth bounds, 50 undo rounds, bounded SSE and event payloads. Disclose truncation, gaps, omitted scope and unavailable undo. Keep project roots, cancellation, request identity, receipts and replay protection. Never retry an uncertain send/write or multiply/reset explicit limits to evade them. Cost remains visible, not capped.

## Proof contract

- [ ] OPEN: long work must not hit old ceilings. Batch 1 crosses former edit, route and fallback ceilings; long/quiet work completes or honors explicit cancellation and deadline, with honest undo availability.
- [ ] OPEN: scans finish or say they stopped. Batch 2 finishes large scans or reports the scanned and omitted scope without claiming unseen history or repeating effects. An exact resumable partial result is not required.
- [ ] OPEN: no omissions in search and todo. Batch 3 reaches search, todo, roster and queued-work remainder without omissions/duplicates; cancellation and output gaps are visible.
- [ ] OPEN: authored workflows and voice stay usable. Batch 4 keeps authored workflows, subprocess inputs, user-model context and voice usable beyond former limits with honest resource outcomes.
- [ ] OPEN: keep sender identity only. All batches retain sender identity, persistence and recovery safety. Use existing worthwhile checks and normal review, not a new test suite or gate.
