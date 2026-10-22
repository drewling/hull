# Slice 03 close report: foundation

Date: 2026-10-22. Status: **close report, for the reviewer's proof judgment**. This report records merged implementation and evidence without treating partial or fixture-only coverage as end-to-end acceptance. Judgment is recorded in `rig proof`, not here.

## GOAL requirements covered by this slice

| GOAL requirement | Proof | PRs | Boundary |
|---|---|---|---|
| 1. Fully Rust app and harness | Headless Runtime, Store, broker and MCP wiring run as Rust crates with public-boundary acceptance tests (`crates/runtime/tests/f5a2_acceptance.rs`, `f5a3_acceptance.rs`). | #66, #79, #89, #86, #93 | One consistent architecture. The desktop app is slice 04. |
| 2. Latest MCP support | Stdio and Streamable HTTP fixture tests (`crates/mcp/tests/protocol.rs`) and Runtime authorization (`f5a3_acceptance.rs`). | #27, #40, #43, #89 | Local fixture servers. No remote production MCP service was exercised. |
| 3. Broad provider support, fallback, cost | Anthropic and OpenAI adapters with fixture tests. **Live proof RETRACTED (2026-10-22):** one real tool call per provider ran on a Jcode-owned credential and borrowed client identity, so it is not Hull-owned-auth proof, see `docs/qa/live-provider-proof.md`. To be redone on Hull Keychain or API-key credentials. Anthropic `claude-sonnet-4-5`, 4253 ms, 1465 in and 131 out tokens, tool ok, estimated $0.00636. OpenAI `gpt-6-astra` via ChatGPT OAuth (Codex backend), 6106 ms, 484 in and 68 out tokens, tool ok, estimated $0.00824. | #23, #30, #32, #42, #54, #62, #68, #92, #117, #128, #134 | Only two providers exist, not jcode's full set. Fallback is proven with fixtures only, a forced real-provider failure was not run. Costs are estimates from stated rates, not billing records. The OpenAI API key path returns 401, only the OAuth path works. |
| 11. Survives restarts, idle shutdown | Restart, lifecycle and wake tests (`f5b_acceptance.rs`, `f6_runtime_restart_acceptance.rs`, `f6_process_preflight.rs`). Interrupted-turn recovery: Store #116 and #119, Runtime #122, with core-qa's child-kill acceptance (a mid-turn process kill, reopen, then explicit retry that does not repeat a settled effect) passing on the pre-squash PR head `bb386e3` (merge commit `9eaae25`). | #93, #96, #105, #109, #110, #114, #116, #119, #122, #124 | The child-kill acceptance is core-qa's external test (SHA-256 `a33e9bcb...`), not yet a committed mainline file. Manual macOS sleep/resume was not run. |
| 13. Stays light | Runtime-only baseline in `docs/qa/f6-runtime-footprint.md`. | #112, #115 | Runtime only. UI, launcher, MCP server and process counts are not measured. GOAL 13 has no numeric budget. |

**Deferrals, with reasons:** F3b (the remaining provider families, auth matrix and catalog routing beyond Anthropic and OpenAI) is deferred because two working providers are enough for the foundation proof and the rest can land in small provider-family PRs alongside slices 04 to 05. It stays open in the 03 PLAN. Manual macOS sleep/resume needs a physical laptop sleep and is a manual check, not a close blocker. Both are recorded as v1 gaps.

## Outcome

The Hull foundation now has shared domain contracts, a durable SQLite store, provider adapters, MCP transports, a headless Runtime and tool broker, lifecycle/recovery support, restart/concurrency probes, and a Runtime-only footprint baseline. The merged work is substantial, but the SPEC's complete proof contract is not yet established. In particular, the one-flow test through a real provider with forced fallback and Store-recorded cost is covered in parts, not as one run. The UI and launcher are outside the measured footprint. The live-provider proof and the F5c interrupted-turn proof have since landed, with the gaps listed below.

## Merged work

Relevant implementation and verification PRs on `main` include:

- **Foundation contracts and persistence:** #21 and #57 (`hull-core` types and validation); #31 and #53 (`hull-store` queue lifecycle and recovery); #63 (atomic cancellation); #96 and #105 (startup/lifecycle and staged-write recovery); #106 and #114 (settled-write and coordinator/process coverage); #116 (interrupted-run Store state). Store tests use temporary SQLite and, where applicable, real filesystem fixtures.
- **Providers:** #23, #30, #32, #35, #42, #54, #62, #68, #92 and #117. This adds bounded SSE/provider routing, the provider boundary, Anthropic Messages and OpenAI Responses adapters, edge-case handling and Anthropic OAuth support. Adapter tests use local fixture servers. **A merged adapter is not evidence of a credentialed live-provider run.**
- **MCP and Runtime:** #27, #40 and #43 (stdio and Streamable HTTP transport work and diagnostic handling); #66, #79 and #89 (Runtime facade, durable tool broker and production MCP wiring); #86 (public tool acceptance); #101 (F5b Store QA probes); #93 (F5b Runtime lifecycle/recovery); #109 and #110 (restart and lifecycle probes).
- **Footprint evidence:** #112 measured the Runtime-only baseline; #115 corrected metric attribution and table values. #118 restored workspace formatting and Clippy gates.

This is a relevant-PR index, not a claim that every historical Slice 03 PR is listed. Slice 04 UI work and unrelated CI or planning changes are omitted. #116, #119 and #122 are the merged F5c work.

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
- **Credentialed live-provider proof:** RETRACTED. The one-tool-call run in #128 used a Jcode-owned credential and borrowed client identity, which Hull must not do. It must be redone on Hull-owned credentials. Not done: a forced real-provider failure with fallback, and cost read back from the Store instead of estimated by the example. An earlier Anthropic `Protocol` failure was not reproduced, so its root cause is unknown.
- **F5c interrupted-turn proof:** done. Store #116 and #119, Runtime #122. Evidence is the Store tests in `crates/store/tests/f5c_interrupted.rs`, the Runtime tests `generate_retry_has_own_command_receipt_and_preserves_original_uncertainty`, `explicit_retry_uses_new_attempt_and_replays_without_redispatch` and `architect_recovery_allows_new_generation_without_stale_recovery_lease`, plus core-qa's child-kill acceptance as external evidence on `bb386e3`. Landing that acceptance as a committed test is a follow-up.
- **Complete SPEC proof contract:** the single flow of project, seat, real-provider tool call, forced failure with fallback and recorded cost is covered in parts, not as one run. The live proof covers the real-provider tool call and estimated cost. Fixtures cover fallback. Do not read the parts as one end-to-end execution.
- **Numeric GOAL 13 footprint thresholds:** none are specified for these startup, idle-RSS or per-seat-RSS values. The baseline does not establish a pass or fail against an invented threshold.

## Close decision

**Not marking Slice 03 closed in this document.** The report is a factual evidence summary for the reviewer's `rig proof judge`. The reviewer judges each SPEC item against files under `docs/reports/` and `proof/`, and the gaps above are what the judgment should weigh.
