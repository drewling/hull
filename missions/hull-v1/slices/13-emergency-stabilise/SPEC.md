---
id: OPR.99.0.17.13
slice: 13-emergency-stabilise
mission: hull-v1
status: active
stage: wip
created: 2026-10-31
intent: "Complete the active Slice 13 audit and footprint work, then return to slices 04 to 12."
---

# Slice 13: Emergency stabilise

Initial owner decision (Tayo, 2026-10-31): these five items were the top priority, with direction for all seats to work them until each had evidence before returning to the normal slice queue. This active-scope direction was superseded by the correction below. Do not add new gates, trackers or docs beyond the ones named here. Reliability on send, persistence and data-loss paths is not traded away.

Current owner direction (2026-11-01): items 1 and 3 are complete and closed from active Slice 13 tracking. Former item 2 is not done. All undelivered work promised by each Slice 04 to 11 SPEC, including every unticked proof-contract box whether or not it appears in an Acceptance gaps list, remains ordinary slice work outside Slice 13. A slice is done only when its full SPEC is delivered. Only items 4 and 5 remain active here. This scope correction does not accept any Slice 04 to 11 work or mark Slice 13 accepted.

## Why

An outside audit of origin/main found: the build queue is one serialized lane (Mac load about 28, seats yielding Cargo, zero merges in some hours), 12 slices are open and none closed, docs and status churn has crept back (295 docs commits vs 196 feature commits in 7 days), the backend is large for what GOAL asks (Runtime ~93k lines, Store ~58k, app ~63k, ~1,500 tests), and GOAL item 13 (stays light) has no accepted footprint baseline after a month.

## Original five items

1. **Build throughput.** Measure where a PR's validation time goes (queue wait vs compile vs tests). Then fix the biggest cause with the simplest change: allow a small number of parallel gates sized to load, faster linker and caching, split slow test targets, never rebuild an unchanged head. Done when median time from "ready" to "validated" drops clearly (state the before and after numbers) and Mac load stays reasonable while all seats work.
2. **Close the open slices.** For each of slices 04 to 11, list the acceptance gaps still open. Close each gap with evidence, or cut it with a one-line entry in DECISIONS.md (marked REVISIT if Tayo should look). The 2026-11-01 owner correction keeps this item unfinished and outside Slice 13: all undelivered work promised by each full SPEC, including unticked proof-contract boxes not listed under Acceptance gaps, remains normal slice work. A slice is done only when its full SPEC is delivered.
3. **Cut process ceremony.** Docs ride with the feature PR, no docs-only PRs. Collapse PROGRESS.md and the NOTES.md nit list into one short current list per slice, delete stale lines and superseded docs. Done when docs-only PRs stop, and the doc set is smaller and each fact lives in one place.
4. **Backend size audit and trim.** Rank the biggest modules in runtime and store. For each, name the GOAL requirement it serves and the failure it prevents. Remove or simplify what no named requirement needs (unused stages, types, variants, test scaffolding that mirrors the code). Done when a report lists what was removed with lines saved, tests still pass, and nothing on send or data-loss paths lost protection. Prefer deleting over rewriting. The tested target, not a quota, is about 30% off combined Runtime and Store, about 45,000 lines. Audit redundant test scaffolding, V2 web, hooks and skills, and unused stages, types and variants. Protect send, persistence and data-loss paths unless the failure they prevent no longer applies. If less can be safely cut, explain why per module; report lines removed per PR.
5. **Footprint baseline (GOAL 13).** Run the existing footprint matrix (1, 5, 20 seats, idle and active, one coordinator, real SQLite, fake provider, local MCP) and accept it as the baseline with raw samples. Set memory budgets from it. Done when the baseline is merged and a single script can re-run it before slice acceptance.

## Current ownership

Main-lead assigns owners across the seats for active items 4 and 5. The former instruction to prioritize items 1 and 5 and keep all five items active is superseded by the current owner direction above. Normal Slice 04 to 11 work includes every undelivered promise in each full SPEC and every unticked proof-contract box, even if not listed under Acceptance gaps. It continues through the existing mission and per-slice progress files; it is not a Slice 13 lane. A slice is done only when its full SPEC is delivered.

For Slice 13 only, large cohesive PRs are allowed despite the small-PR rule; exact-head Clippy and tests and a reviewer read remain required.

## Exit

Items 4 and 5 have their required evidence in reviewed PRs. Items 1 and 3 are closed by owner direction. Former item 2 remains unfinished normal Slice 04 to 11 work, including every undelivered full-SPEC promise and unticked proof-contract box, not just items listed under Acceptance gaps. It is not a Slice 13 exit condition. Do not report item 2 or any Slice 04 to 11 slice as accepted because Slice 13 exits; a slice is done only when its full SPEC is delivered. Apply the existing general-rule updates to AGENTS.md and DECISIONS.md once, coordinating with any in-flight documentation changes, then return to slices 04 to 12. Slice 13 remains unaccepted until its active items 4 and 5 meet their proof contracts.
