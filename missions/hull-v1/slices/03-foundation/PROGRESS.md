# Progress — Phase 1: Foundation

<!-- mission-status:start -->
## Generated mission status

Source: committed `status-snapshot.json`. Narrative below is hand-written history, not the current status projection.
Updated: 2026-10-23T20:36:34Z. Observed main: `38679f639c8226dd0e37ba0f31e605d110f0d5ab`.
State: **accepted**. Proof: **3/3 accepted**.
Merged PRs: #14, #16, #19, #20, #21, #22, #23, #24, #25, #27, #28, #29, #30, #31, #32, #33, #34, #35, #36, #37, #38, #39, #40, #42, #43, #45, #46, #53, #54, #55, #56, #57, #58, #59, #60, #61, #62, #63, #64, #66, #68, #71, #73, #75, #76, #77, #79, #86, #89, #92, #93, #95, #96, #98, #99, #100, #101, #105, #106, #109, #110, #112, #114, #115, #116, #117, #118, #119, #120, #122, #124, #126, #128, #133, #134, #135, #137, #139, #140, #141, #142, #143, #144, #145, #146, #147, #148, #150, #151, #152, #153, #154, #155, #156, #157, #158, #159, #160, #161, #162, #164, #166, #171, #172, #174, #176, #178, #179, #182, #183, #184, #186, #187, #189, #190, #191, #219, #223, #225, #227, #231, #233, #234, #235, #237, #241, #249, #263, #274, #278, #285, #287, #301, #305, #306, #317, #322, #323.
Plan: 16/16 items done (merged delivery, not slice acceptance).
<!-- mission-status:end -->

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

- 2026-10-21: foundation crates and runtime facade merged, proof pending. See [slice 03 report](../../../../docs/reports/slice-03.md) and [acceptance](../../../../docs/qa/foundation-acceptance.md).
- No end-to-end restart proof, footprint numbers or live-provider proof exists yet.
- 2026-10-31: post-acceptance Runtime hardening adds DNS failure context capped at 512 bytes and limited to the URL origin, omitting path, query and fragment. Offline resolver-error and empty-answer coverage passed with `scripts/cargo-gate cargo test -p hull-runtime dns_resolution_errors_include_bounded_redacted_origin_context -- --nocapture`.
