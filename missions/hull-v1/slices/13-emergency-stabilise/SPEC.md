---
id: OPR.99.0.17.13
slice: 13-emergency-stabilise
mission: hull-v1
status: active
stage: wip
created: 2026-10-31
intent: "Fix the five things slowing Hull down and making it heavier than it should be, then return to slices 04 to 12."
---

# Slice 13: Emergency stabilise

Owner decision (Tayo, 2026-10-31): these five items are the top priority. All seats work them until each has evidence, then return to the normal slice queue. Do not stop partway. Do not add new gates, trackers or docs beyond the ones named here. Reliability on send, persistence and data-loss paths is not traded away.

## Why

An outside audit of origin/main found: the build queue is one serialized lane (Mac load about 28, seats yielding Cargo, zero merges in some hours), 12 slices are open and none closed, docs and status churn has crept back (295 docs commits vs 196 feature commits in 7 days), the backend is large for what GOAL asks (Runtime ~93k lines, Store ~58k, app ~63k, ~1,500 tests), and GOAL item 13 (stays light) has no accepted footprint baseline after a month.

## The five items

1. **Build throughput.** Measure where a PR's validation time goes (queue wait vs compile vs tests). Then fix the biggest cause with the simplest change: allow a small number of parallel gates sized to load, faster linker and caching, split slow test targets, never rebuild an unchanged head. Done when median time from "ready" to "validated" drops clearly (state the before and after numbers) and Mac load stays reasonable while all seats work.
2. **Close the open slices.** For each of slices 04 to 11, list the acceptance gaps still open. Close each gap with evidence, or cut it with a one-line entry in DECISIONS.md (marked REVISIT if Tayo should look). Done when every slice is either closed or has an explicit short list of remaining gaps with owners. No new slice work starts in a slice that has an unreviewed gap list.
3. **Cut process ceremony.** Docs ride with the feature PR, no docs-only PRs. Collapse PROGRESS.md and the NOTES.md nit list into one short current list per slice, delete stale lines and superseded docs. Done when docs-only PRs stop, and the doc set is smaller and each fact lives in one place.
4. **Backend size audit and trim.** Rank the biggest modules in runtime and store. For each, name the GOAL requirement it serves and the failure it prevents. Remove or simplify what no named requirement needs (unused stages, types, variants, test scaffolding that mirrors the code). Done when a report lists what was removed with lines saved, tests still pass, and nothing on send or data-loss paths lost protection. Prefer deleting over rewriting. The tested target, not a quota, is about 30% off combined Runtime and Store, about 45,000 lines. Audit redundant test scaffolding, V2 web, hooks and skills, and unused stages, types and variants. Protect send, persistence and data-loss paths unless the failure they prevent no longer applies. If less can be safely cut, explain why per module; report lines removed per PR.
5. **Footprint baseline (GOAL 13).** Run the existing footprint matrix (1, 5, 20 seats, idle and active, one coordinator, real SQLite, fake provider, local MCP) and accept it as the baseline with raw samples. Set memory budgets from it. Done when the baseline is merged and a single script can re-run it before slice acceptance.

## Lanes

Main-lead assigns owners across all seats, one lane per item, items 1 and 5 first since they unblock the rest. Use idle seats immediately. In-flight PRs that are close to merge finish first, other feature work pauses until the five items have evidence.

For Slice 13 only, large cohesive PRs are allowed despite the small-PR rule; exact-head Clippy and tests and a reviewer read remain required.

## Exit

All five items have evidence in their PRs. Then update AGENTS.md and DECISIONS.md once, in general terms, with these rules: one slice is accepted before the next starts; docs ride with the feature PR; build gate capacity is sized to the machine; every size or complexity addition names the requirement it serves; footprint baseline is re-run before a slice is accepted. Then return to slices 04 to 12.
