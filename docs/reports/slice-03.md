# Slice 03 close report: foundation

Date: 2026-10-21. Status: **close report draft, not slice acceptance**. Slice 03 SPEC remains `placeholder`; its proof contract has not been fully judged. This report records merged implementation and available evidence without treating partial or fixture-only coverage as end-to-end acceptance.

## Outcome

The Hull foundation now has shared domain contracts, a durable SQLite store, provider adapters, MCP transports, a headless Runtime and tool broker, lifecycle/recovery support, restart/concurrency probes, and a Runtime-only footprint baseline. The merged work is substantial, but the SPEC's complete proof contract is not yet established. In particular, the required one-flow test through a real provider, fallback, tool call and recorded cost is not evidenced here. The UI and launcher are outside the measured footprint, and two owner proofs remain pending below.

## Merged work

Relevant implementation and verification PRs on `main` include:

- **Foundation contracts and persistence:** #21 and #57 (`hull-core` types and validation); #31 and #53 (`hull-store` queue lifecycle and recovery); #63 (atomic cancellation); #96 and #105 (startup/lifecycle and staged-write recovery); #106 and #114 (settled-write and coordinator/process coverage); #116 (interrupted-run Store state). Store tests use temporary SQLite and, where applicable, real filesystem fixtures.
- **Providers:** #23, #30, #32, #35, #42, #54, #62, #68, #92 and #117. This adds bounded SSE/provider routing, the provider boundary, Anthropic Messages and OpenAI Responses adapters, edge-case handling and Anthropic OAuth support. Adapter tests use local fixture servers. **A merged adapter is not evidence of a credentialed live-provider run.**
- **MCP and Runtime:** #27, #40 and #43 (stdio and Streamable HTTP transport work and diagnostic handling); #66, #79 and #89 (Runtime facade, durable tool broker and production MCP wiring); #86 (public tool acceptance); #101 (F5b Store QA probes); #93 (F5b Runtime lifecycle/recovery); #109 and #110 (restart and lifecycle probes).
- **Footprint evidence:** #112 measured the Runtime-only baseline; #115 corrected metric attribution and table values. #118 restored workspace formatting and Clippy gates.

This is a relevant-PR index, not a claim that every historical Slice 03 PR is listed. Slice 04 UI work and unrelated CI or planning changes are omitted. #119 is an open tests-only F5c follow-up at the time of this draft and is not listed as merged.

## Evidence mapped to the Slice 03 SPEC

| SPEC requirement | Merged implementation and evidence | Status and boundary |
|---|---|---|
| 1. Harness, tool calls, streaming and cancellation | `crates/runtime/tests/f5a2_acceptance.rs`, `f5a2_process_acceptance.rs`, `f5a3_acceptance.rs`; provider stream fixtures in `crates/providers/src/adapters/tests.rs` and `openai_tests.rs`; Store cancellation coverage in `crates/store/tests/f2b_acceptance.rs` and `f5b_acceptance.rs`. | Public Runtime tool/effect, streaming, cancellation and MCP paths have fixture-backed acceptance. This does not substitute for the SPEC's complete real-provider end-to-end flow. |
| 2. Providers, model choice, fallback and cost | Provider contract and routing code in `crates/providers`; fixture tests under `crates/providers/src/adapters/`; routing and usage assertions in provider tests and `crates/store/tests/f2b_acceptance.rs`. See PRs #23, #30, #32, #42, #54, #62, #68 and #92. | Provider adapters and fallback/usage paths have local fixture evidence. The broader baseline-provider inventory and a live-provider execution are not established by this evidence. |
| 3. MCP stdio and Streamable HTTP | MCP protocol fixture `crates/mcp/tests/protocol.rs` with local server fixture `crates/mcp/tests/fixtures/server.py`; production Runtime integration in `crates/runtime/tests/f5a3_acceptance.rs`. | Local fixture tests cover transport discovery/call paths and Runtime authorization/correlation. These are local fixtures, not a remote production service. |
| 4. Core model, file persistence and recovery | Store acceptance in `crates/store/tests/store_acceptance.rs`, `f2b_acceptance.rs`, `f5b_acceptance.rs`, `f5b_store_followups.rs`, `f6_store_concurrency.rs`; Runtime recovery and process probes in `crates/runtime/tests/f6_runtime_restart_acceptance.rs` and `f6_process_preflight.rs`. | Durable SQLite, staged writes, replay/recovery boundaries, reopen and bounded child-process/second-process checks have targeted evidence. The explicit interrupted-turn Runtime proof remains pending below. |
| 5. Idle shutdown and wake | Store lifecycle/wake evidence in `crates/store/tests/f5b_acceptance.rs`, `f5b_store_followups.rs`; Runtime lifecycle tests and public restart probes in `crates/runtime` tests; PRs #93, #96, #105 and #110. | Lifecycle and wake behavior has automated evidence. Manual macOS sleep/resume and real desktop/launcher behavior are not proven. |

The original SPEC proof contract additionally calls for a single headless end-to-end run that creates a project and seat, invokes a tool through a real provider, exercises provider failure and fallback, and verifies cost attribution, plus crash/restart and idle/wake checks and independent review. The evidence above does not establish that entire combined real-provider flow. The slice's `PROGRESS.md` and `PROOF.md` still require owner-maintained proof/judgment rather than being replaced by this summary.

## Runtime-only footprint

The release-profile measurement and method are documented in [`docs/qa/f6-runtime-footprint.md`](../qa/f6-runtime-footprint.md), with raw observations in [`docs/qa/f6-runtime-footprint.csv`](../qa/f6-runtime-footprint.csv). It uses the real Runtime and SQLite Store with an in-process fixture provider, no UI, launcher, MCP server, or external provider. It measures 0, 1, 5 and 20 logical seats, idle and active, three 20-second samples per cell. The startup interval is Store open through Runtime construction and one bounded startup snapshot. This is not cold process launch or usable-app readiness.

Selected means from the report:

| Seats | State | Startup mean, ms | RSS mean start → end, KiB | CPU mean, percent of one core |
|---:|---|---:|---:|---:|
| 0 | idle reference | 1.201 | 9,851 → 9,835 | 0.000 |
| 1 | idle | 1.511 | 10,395 → 10,363 | 0.017 |
| 5 | idle | 0.872 | 10,923 → 10,891 | 0.033 |
| 20 | idle | 0.979 | 11,211 → 11,152 | 0.017 |
| 1 | active | 0.970 | 10,859 → 10,827 | 0.000 |
| 5 | active | 0.940 | 11,221 → 11,093 | 0.017 |
| 20 | active | 0.722 | 11,867 → 11,536 | 0.017 |

These are descriptive measurements, not a threshold result. GOAL 13 defines broad direction but no numeric startup, idle-RSS or per-seat-RSS pass/fail budget. Total and amortized metrics are specified by `docs/qa/footprint-baseline.md`, not attributed to GOAL 13 itself. The report supplies total and amortized RSS observations, but does not measure process counts, MCP connections or file descriptors, so the broader no-multiplication criterion is not established. Fixed sample order and retained allocator pages are disclosed in the baseline; three samples are not a performance guarantee. The 0-seat active-labelled reference has no active request.

## Not proven or pending

- **Manual macOS sleep/resume:** not performed. Automated idle/wake tests are not a substitute for host sleep/resume validation.
- **Simultaneous independent Store connections:** intentionally rejected while a live coordinator owns the Store lock. The second-process test establishes this boundary; it does not prove concurrent independent Store writers are supported.
- **UI and launcher footprint:** not measured. The reported baseline is Runtime-only and excludes the desktop shell and launcher.
- **Credentialed live-provider proof:** **PENDING.** Anthropic OAuth support is merged, but the authorized live smoke and its cost/evidence are owned by core-impl-2. Placeholder for owner completion: `[owner to add exact run evidence, result, and recorded cost]`.
- **F5c interrupted-turn Runtime proof:** **PENDING.** Store interruption state is merged in #116. The separate #119 changes are Store tests only and do not prove Runtime startup reconciliation, child-process mid-turn interruption, or explicit retry behavior. Placeholder for Runtime owner completion: `[owner to add merged Runtime PR/SHA and real mid-turn kill/reopen/retry evidence]`.
- **Complete SPEC proof contract:** not yet demonstrated as one real-provider end-to-end execution with tool call, forced provider failure/fallback and recorded cost. Do not infer this from the separate fixture-backed tests.
- **Numeric GOAL 13 footprint thresholds:** none are specified for these startup, idle-RSS or per-seat-RSS values. The baseline does not establish a pass or fail against an invented threshold.

## Close decision

**Not marking Slice 03 closed in this document.** The report is a factual evidence summary. Slice acceptance remains pending the responsible owners' live-provider and F5c Runtime evidence, completion of the SPEC proof contract, and the required proof judgment recorded in the mission's proof surface.
