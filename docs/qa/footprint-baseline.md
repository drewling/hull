# Slice 03 GOAL 13 footprint baseline

Status: preliminary Runtime-only samples may be recorded, but no accepted GOAL 13 baseline exists. Run the full matrix only after the production Runtime facade, idle/dormancy behavior, MCP lifecycle, and instrumentation/launch contract are integrated.

## Acceptance matrix

Exercise these six cells through the production Runtime facade:

| Seat count | Idle | Active |
|---:|:---:|:---:|
| 1 | required | required |
| 5 | required | required |
| 20 | required | required |

Also record a zero-seat coordinator reference. Use one coordinator, real SQLite, deterministic fake provider, and a controlled real local MCP server. Fixture controls workload only. They must not replace the production runtime. No paid or remote provider calls. Keep per-seat history and output size fixed, and define active concurrency before the run. Active means every configured seat has an acknowledged in-progress provider stream at the sampling barrier, with the same bounded rate and output duration. Idle means durable dormancy after the configured timeout, not merely a quiet live run.

## Measurement protocol

- Record the candidate commit, macOS version, architecture, Rust toolchain, build profile, host/power conditions, workload parameters, MCP endpoint/transport, pooling keys, and all instrumentation commands. Exclude credentials from every artifact.
- Keep the runtime configuration, history, output volume, provider fixture, MCP topology, and sample method comparable across all cells. Warm connections consistently. After a documented settle interval, collect at least five timestamped samples per cell. Preserve raw observations and report median and range. Record errors or unavailable instrumentation explicitly, never as zero.
- Report coordinator RSS and child-process RSS separately, observed process-tree RSS sum, process IDs/count, open MCP sessions/connections by pooling key, and open file descriptors per process and summed. Count stdio child processes and pipes/sessions accurately rather than reporting no MCP connection merely because there is no network socket. Disclose the RSS method and shared-page/double-count caveat.
- For shared-process seats, report total RSS divided by seat count and incremental RSS relative to the zero-seat coordinator as amortized values. Do not invent a directly attributable per-seat process RSS. Count spawned MCP/tool processes separately and include them in the process-tree report.
- Test matching-key MCP session reuse and distinct project/root/auth isolation. Include one grow-to-20 then shrink-to-1 cycle and verify process/session cleanup and reuse without loss of durable state.
- Preserve raw samples and a machine-readable summary with the baseline report. The intended runner is a QA-owned test/script under `crates/runtime/tests/` or an explicitly assigned dev-tool path. Exact launch/provision/ready/teardown commands and instrumentation exports are pending F5, so do not add a guessed CLI wrapper that cannot yet execute against the real facade.

## Runtime diagnostics

The Runtime emits correlated `runtime.run`, `runtime.provider_call`, `runtime.tool`, and `runtime.hook` spans. The CLI, desktop app, and `f6_footprint` example install the shared stderr subscriber at startup. Set `RUST_LOG` to adjust filtering; the default enables Hull Runtime, provider, and MCP targets at info level. CLI diagnostics stay on stderr so JSON and JSONL responses on stdout remain machine-readable. Span fields are identifiers and bounded outcome classes only. Prompts, provider responses, tool arguments/results, hook commands, credentials, endpoints, and auth headers are not tracing fields.

The current `f6_footprint --smoke` path is a preliminary one-seat Runtime/SQLite sample with a deterministic provider fixture. Its three idle and three active observations establish a reproducible initial process RSS reference only. It does not measure the desktop app, launcher, process tree, MCP sessions/connections, or file descriptors, and it does not close any GOAL 13 acceptance row.

### Preliminary Runtime-only sample

Captured 2026-10-26 04:53:01-04:56:25 UTC on candidate `69d7a50d676eb5a881139eea840fde91279db0b9`, macOS 27.2 (Mac17,4, arm64), Rust 1.99.1, Cargo dev profile. The machine was on AC power when checked immediately after the run; host load during the samples was not recorded. Each row is one fresh one-seat Runtime/SQLite fixture process. Idle follows the runner's 2-second preparation and 20-second observation window. Active uses the deterministic fixture provider and a 27-second held stream. Values are raw runner output. RSS is KiB for the runner process only.

Reproduce with `scripts/cargo-gate cargo run -p hull-runtime --example f6_footprint -- --smoke`.

| State | Sample | Startup ms | RSS start KiB | RSS end KiB | CPU % |
| --- | ---: | ---: | ---: | ---: | ---: |
| Idle | 1 | 5.129 | 17072 | 17088 | 0.000 |
| Idle | 2 | 1.999 | 17376 | 17312 | 0.000 |
| Idle | 3 | 1.677 | 17424 | 17360 | 0.000 |
| Active | 1 | 1.936 | 19168 | 19088 | 0.000 |
| Active | 2 | 1.858 | 19840 | 19760 | 0.050 |
| Active | 3 | 1.462 | 19888 | 19808 | 0.000 |

Three-sample medians and ranges, included as descriptive statistics only:

| State | Metric | Median | Range |
| --- | --- | ---: | ---: |
| Idle | Startup ms | 1.999 | 1.677-5.129 |
| Idle | RSS start KiB | 17376 | 17072-17424 |
| Idle | RSS end KiB | 17312 | 17088-17360 |
| Idle | CPU % | 0.000 | 0.000-0.000 |
| Active | Startup ms | 1.858 | 1.462-1.936 |
| Active | RSS start KiB | 19840 | 19168-19888 |
| Active | RSS end KiB | 19760 | 19088-19808 |
| Active | CPU % | 0.000 | 0.000-0.050 |

This small fixture run is not comparable to the required five-sample production matrix. It has no desktop app or launcher, no controlled host-load record, no MCP server or lifecycle measurements, no process-tree aggregation, no file-descriptor counts, and no grow/shrink or isolation exercise. Treat the values as an initial Runtime-process reference, not a footprint acceptance result or threshold pass.

## Regression proposal

The current architect plan proposes investigating median RSS or file-descriptor growth above 20% against a comparable accepted baseline. This remains a provisional review trigger, not an approved product cap or known noise bound. Establish measurement variability from the first baseline and have lead/QA accept or adjust the trigger before later slices use it. Any new default per-seat process or same-key MCP session multiplication is a structural regression independent of the percentage. Required isolated scopes and real tool children remain itemized, not suppressed.

## F6 execution gate and evidence checklist

This checklist is prepared before the measurement runner exists. Do not report a footprint result until the production Runtime facade, idle/dormancy behavior, MCP lifecycle and instrumentation/launch contract are merged. A Cargo test that measures only fixture objects, a standalone MCP process, or the current scaffold does not satisfy this gate.

1. **Pin the run.** Record the merged candidate SHA, macOS version/architecture, Rust toolchain, build profile, host load/power conditions, instrumentation versions and exact commands. Confirm the accepted runtime and MCP launch/ready/teardown interface with their owners. Do not create a guessed CLI or alter implementation-owned manifests from QA.
2. **Fix the workload.** Create real projects/seats through the public Runtime path using real SQLite. Use the same bounded scripted provider stream, transcript/history size, output duration, active concurrency, local MCP server, endpoint/transport and pooling-key layout at every seat count. Keep all credentials out of logs and evidence.
3. **Establish the reference and cells.** Measure the zero-seat coordinator reference, then 1/5/20 seats in both states. For active samples, wait at a deterministic barrier until every seat has an acknowledged in-progress stream. For idle samples, use the configured Runtime idle timeout, record the exact configuration source/value once F5b freezes it, and observe durable dormancy/resource release. Until then, that setting remains an explicit F5b dependency, not a guessed default. Warm shared connections consistently and apply the same documented settle interval.
4. **Capture, do not summarize away.** Save every timestamped raw sample and sample error. For each cell report median and range for coordinator RSS, child RSS, observed process-tree RSS, process count/PIDs, open MCP sessions/connections by key and file descriptors per process and total. Preserve the instrumentation output and machine-readable summary beside this document; explain RSS shared-page/double-count limits.
5. **Exercise reuse and isolation.** At the same seat counts compare matching MCP keys for reuse, then vary project, root, credential revision and capability/authorization key and verify required isolation. Include stdio child/pipes and sessions in counts. Grow 1 to 20 and shrink 20 to 1, then verify child/session cleanup, same-key reuse and durable Runtime state.
6. **Review variance and disposition.** Repeat cells if host load or sample spread makes comparisons unstable. Report total and amortized RSS, including incremental RSS against the zero-seat reference, without attributing shared-process RSS to fictional seat processes. Treat the 20% proposal as an investigation trigger only until lead/QA accept it against observed variability. Record structural regressions separately, including default per-seat processes or same-key session multiplication.
7. **Separate proof classes.** Label deterministic provider-fixture evidence, real local MCP evidence, credentialed provider evidence, and manual macOS checks independently. GOAL 13's no-paid-call boundary applies. If a real local server, instrumentation permission, or authorized provider route is unavailable, state the specific gap as unavailable/blocked, never as zero or passed.

## Deferred evidence

The preliminary Runtime-only values above do not establish an accepted footprint baseline, current threshold pass, or GOAL 13 completion. The full measurement remains blocked until all F6 acceptance steps are satisfied, including a controlled local MCP server, the 0/1/5/20-seat matrix, at least five samples per cell, process-tree and file-descriptor measurements, MCP session/connection accounting, and grow/shrink plus isolation evidence. The separate Slice 04 U7 native app/frame workload does not replace these runtime footprint cells.
