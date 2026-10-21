# Progress — Phase 1: Foundation

> Current state and retained outcomes for this slice. In-process steps belong
> in the working agent's todo tool. For current acceptance under the selected
> proof policy, run `rig proof show <slice>`; this log is not a second checklist.
> See the `mission-slice-sop` skill and the conventions SSOT
> (`docs/reference/sdlc-conventions.md` in the OpenRig source repository,
> `$OPENRIG_HOME/reference/sdlc-conventions.md` when installed).

## Current state

State on 2026-10-21 18:10Z, main at aa00e80: IN PROGRESS, not accepted. This slice owns the foundation gate, and nothing in slices 04 to 08 may outrun it.

Done and merged (each on green CI, reviewer Merge OK, architect PASS for interface code):
- F1 core types: #21, #22, #57.
- F2a and F2b Store: #31, #53, #63.
- F3 providers, fixture-tested only: #23, #30, #32, #35, #42, #54, #62, #68, #92.
- F4 MCP: #27, #40, #43.
- F5a runtime facade, tool broker, production MCP wiring: #66, #79, #89, with QA acceptance #86.
- Contract and QA docs: #14, #16, #24, #29, #34, #36, #59, #60, #75 to #77.

Left to close:
1. F5b. Store seam PR #96 (architect source PASS, reviewer P2 on the claim_wake retry-deadline test being fixed). Runtime PR #93 (draft: idle and backoff policy, shutdown quiescence). Then Store-backed reconciliation, wake, human lease and fence checks in #93, a real subprocess restart test, and the flaky drain-deadline test fixed.
2. F6 acceptance by core.qa: end-to-end run, kill and restart proof, GOAL 13 footprint baseline.
3. Credentialed live-provider run using existing local auth. None exists yet.
4. F3b broader provider matrix, or a recorded scope decision.
5. `rig proof judge` on each SPEC item, then `docs/reports/slice-03.md`.

Next action: land #96, integrate into #93, then F6. Estimate to close: about 3 to 5 hours of wall time if the machine load stays workable. Load has repeatedly spiked above 100 when seats build at once, which is the main schedule risk. A shared cargo lock now serializes builds.

## Outcomes

- 2026-10-21: foundation crates and runtime facade merged, proof pending. See [slice 03 status](../../../../docs/reports/slice-03-status.md) and [acceptance](../../../../docs/qa/foundation-acceptance.md).
- No end-to-end restart proof, footprint numbers or live-provider proof exists yet.
