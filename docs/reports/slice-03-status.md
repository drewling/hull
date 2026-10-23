# Slice 03 status (foundation), 2026-10-21 07:31Z

Status report, not the slice close report. Slice 03 is not accepted. `main` is at the merge of PR #45.

## Done and merged

| Task | PRs | Evidence |
|---|---|---|
| Design, plan, interfaces | #14, #16 | `foundation-interfaces.md`, `03-foundation/PLAN.md` |
| GOAL 13 footprint protocol | #19 | row 13 in `validation.md`, 1/5/20 seat protocol, 20% trigger (provisional) |
| QA scaffold and fixtures | #20, #24, #29, #34, #36 | 7 support-contract tests, fixture-only, labelled as such |
| F1 `hull-core` | #21 | 14 public contract tests, historical Rust 1.88 validation, shared pins |
| F2a `hull-store` | #31 | 9 real SQLite acceptance tests, sync Store, 13 signatures |
| F3a providers (partial) | #23, #30, #32, #35, #42 | SSE framing, route fallback, `decide()`, provider trait, 24 tests |
| F4 `hull-mcp` | #27, #40, #43 | stdio and Streamable HTTP, negotiated 2026-07-28 and 2025-11-25, broker denial gives zero server calls, cancel after commit is Uncertain |
| Contract docs | #22, #25, #28, #33, #37, #38, #39, #45 | queue events, ProviderCallId, F2b recovery, usage and transcript signatures |
| ADR 0007 (U0 targets) | #26 | provisional, unmeasured |
| Slice 04 and 05 plans, PRODUCT.md | #18, #41, #44 | docs only |

Every code PR merged only on green CI, the reviewer's written Merge OK and, for interface code, the architect's independent repro. Reviewer findings that were fixed rather than argued include: unapproved-route retry in `decide()` (merged in #30, caught the next minute, fixed in #32, nothing consumed it), quadratic SSE push (12.6 s to 12 ms), MCP session key, cancel-after-commit classification, six clippy lints that only the pinned 1.99.1 toolchain flagged.

## Open

No PRs are open at this time of writing. In flight on branches:

- **F2b `hull-store` recovery** (core.impl). Run and attempt transitions, effect intent and settle, staged writes with `FileWriteSettled`, wake claim and lease, `record_usage`, `commit_transcript`. Transcript commit test passes against real SQLite. Pending: usage and transcript tests, wake and lease tests, full checks. Signatures are frozen and merged in #45. Reviewer P3s answered: usage revision per report key, Unknown status only upgrades, late usage validates the original attempt fence, transcript after a terminal run needs the original run fence.
- **F5a1 runtime facade** (core.impl-2). Stacked on #42. Provider-only streamed generation through a scripted adapter, durable run, attempt and usage, cancellation. Blocked only on F2b `record_usage` and `commit_transcript`.
- **F3b** provider matrix and real vendor adapters. Deferred behind F5a1.
- **Slice 06 plan** (architect), U0 prep (ui.impl, held), footprint script (core.qa, held).

## Critical path

F2b, then F5a1, F5a2, F5a3 (serial), then F5b, then F6 acceptance and the GOAL 13 baseline. F5a2 also carries Broker error sanitising. Nothing in slice 04 starts before the foundation gate is recorded.

## ETA

These are estimates, not commitments, and each step goes through review.

- F2b PR: about 30 to 60 minutes from 07:30Z.
- F5a1: about 1 to 2 hours after F2b merges.
- F5a2, F5a3, F5b: each roughly 1 to 2 hours, serial, so F5 lands in the order of 5 to 8 hours.
- F6 acceptance and baseline: after F5b.

## GOAL 13 footprint baseline plan

Protocol is merged (#19) and aligned in `docs/qa/footprint-baseline.md`. QA will not write a launch wrapper or populate numbers until F5a3 and F5b exist, because the launch, ready and teardown hooks do not exist yet. Once they do, core.qa measures RSS, processes, MCP connections and file descriptors at 1, 5 and 20 seats, idle and active, against a zero-seat reference, with a deterministic fake provider, real SQLite and a local MCP server. The 20% regression trigger is provisional until the first real baseline. The GPUI numbers from ADR 0007 are separate and come from U0.

## Not verified

- No end-to-end run through a public runtime facade. No runtime exists yet.
- No crash and restart proof on a real runtime. Store-level recovery only.
- No footprint numbers. No UI performance numbers.
- No credentialed live provider proof.
- Awake-only scheduling remains a known gap (DECISIONS, REVISIT).

## Open P3s carried

ADR bodies that still say "Proposed decision", the architecture README status, `rust-version` 1.85 wording in the old scaffold, core `ToolCall` deserialize name check (owed by core.impl after F2b), Broker error sanitising (F5a2), `cc` build dependency logged in ADR 0006 (done in #43).
