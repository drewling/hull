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
- Preserve raw samples and a machine-readable summary with the baseline report. The existing QA runner is `crates/runtime/examples/f6_footprint.rs`; it provides preliminary Runtime-only measurements, not the accepted production-facade matrix. Exact launch/provision/ready/teardown commands for the accepted production workload remain pending F5, so do not add a guessed CLI wrapper that cannot execute against the real facade.

## Runtime diagnostics

The Runtime emits correlated `runtime.run`, `runtime.provider_call`, `runtime.tool`, and `runtime.hook` spans. The CLI, desktop app, and `f6_footprint` example install the shared stderr subscriber at startup. Set `RUST_LOG` to adjust filtering; the default enables Hull Runtime, provider, and MCP targets at info level. CLI diagnostics stay on stderr so JSON and JSONL responses on stdout remain machine-readable. Span fields are identifiers and bounded outcome classes only. Prompts, provider responses, tool arguments/results, hook commands, credentials, endpoints, and auth headers are not tracing fields.

The `f6_footprint` runner now accepts `--samples N`; the default remains three to preserve the original smoke's six observations (three idle and three active). `--smoke --samples 1` is a short implementation check, not the comparable smoke. Full `--measure --samples 5` is the intended broader evidence run after the code pass. Each observation keeps runner RSS and CPU, and adds sampled process-tree RSS, child RSS, process count/PIDs, and descriptor counts for the runner and discovered descendants. RSS values are summed resident sizes and may double-count shared pages. Descriptor counts use `lsof`; unavailable instrumentation is printed as `unavailable`, not zero.

`--mcp-cycle` uses the existing local stdio MCP fixture with a deterministic fake provider. For project A it captures 1, then exactly 20, then 1 work items at a barrier that holds their post-tool provider responses. The active count is read from the provider gate at each sample, and the run fails if the requested count is not held or work finishes before the barrier. Because the barrier is after the MCP tool result, those work items have exercised the local MCP session and are awaiting their final response. It checks one fixture server start and cumulative tool calls to show the same project session is reused, then drives project B and checks it receives its own server process and call log. The latest post-main cycle reported tree RSS of 69,408, 72,208, and 72,592 KiB at grow-1, grow-20, and shrink-1, respectively, with three observed processes at each stage: the runner plus two fixture servers. Shutdown markers verify both fixture children exit. Descriptor totals and per-process counts were available at all three stages. The cycle demonstrates project-scoped reuse/isolation for this fixture path, not independent variation of every credential/root pooling key. The shrink is active workload from 20 to 1; durable seat/task records remain because Runtime exposes no deletion operation here. This is harness capability evidence, not a completed GOAL 13 matrix or acceptance result.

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

The reviewer-corrected capability smoke was captured 2026-10-26 in `~/.jcode/scratch/c16-harness-capability/smoke-review-fix.log` using `--smoke --samples 1` after merging current main. It exercises one idle and one active Runtime-only sample with the process-tree sampler. No subprocess was present in either sample: the tree matched the runner, with process count one and no child RSS. Idle runner/tree RSS was 16,672 to 15,392 KiB and active runner/tree RSS was 19,696 to 17,552 KiB. Descriptor count was 22 at both ends of both samples. The process-list `ps` subprocess is explicitly removed from workload process/RSS/FD totals, and `lsof` probes run after the tree snapshot, so instrumentation is not counted as workload. This one-repeat smoke validates the instrumentation path only and is not comparable to the original three-repeat smoke or the five-repeat matrix.

## Harness capability and current limits

The example now retains three samples by default, accepts `--samples N`, and plans 0/1/5/20-seat idle/active cells. The `--smoke` mode remains a one-seat pair of states, with default repeat count three. Use `--smoke --samples 1` only to quickly validate instrumentation changes. `--mcp-cycle` separately exercises local stdio MCP lifecycle and the 1→20→1 active-workload reuse/isolation path. These modes are not interchangeable with the full matrix: the MCP cycle uses one Runtime and does not establish durable idle dormancy, and the current matrix still lacks the production launch/app workload and acceptance protocol above.

Do not mark any GOAL 13 row complete from this harness-capability PR. Capture the full five-or-more-repeat matrix with the same current signed binary and same smoke method after the code pass, preserve raw output, and report unavailable metrics explicitly. The earlier checkpoint values above remain preliminary and must not be mixed with new tree-level values as if they were one series.

## Regression proposal

The current architect plan proposes investigating median RSS or file-descriptor growth above 20% against a comparable accepted baseline. This remains a provisional review trigger, not an approved product cap or known noise bound. Establish measurement variability from the first baseline and have lead/QA accept or adjust the trigger before later slices use it. Any new default per-seat process or same-key MCP session multiplication is a structural regression independent of the percentage. Required isolated scopes and real tool children remain itemized, not suppressed.

## F6 execution gate and evidence checklist

The example is the existing preliminary Runtime-only runner, not a production-facade runner. Do not report a footprint result as GOAL 13 acceptance until the production Runtime facade, idle/dormancy behavior, MCP lifecycle and instrumentation/launch contract are merged. The current example covers preliminary repeat configuration and selected process/MCP observations, but it is not the accepted production matrix.

1. **Pin the run.** Record the merged candidate SHA, macOS version/architecture, Rust toolchain, build profile, host load/power conditions, instrumentation versions and exact commands. Confirm the accepted runtime and MCP launch/ready/teardown interface with their owners. Do not create a guessed CLI or alter implementation-owned manifests from QA.
2. **Fix the workload.** Create real projects/seats through the public Runtime path using real SQLite. Use the same bounded scripted provider stream, transcript/history size, output duration, active concurrency, local MCP server, endpoint/transport and pooling-key layout at every seat count. Keep all credentials out of logs and evidence.
3. **Establish the reference and cells.** Measure the zero-seat coordinator reference, then 1/5/20 seats in both states. For active samples, wait at a deterministic barrier until every seat has an acknowledged in-progress stream. For idle samples, use the configured Runtime idle timeout, record the exact configuration source/value once F5b freezes it, and observe durable dormancy/resource release. Until then, that setting remains an explicit F5b dependency, not a guessed default. Warm shared connections consistently and apply the same documented settle interval.
4. **Capture, do not summarize away.** Save every timestamped raw sample and sample error. For each cell report median and range for coordinator RSS, child RSS, observed process-tree RSS, process count/PIDs, open MCP sessions/connections by key and file descriptors per process and total. Preserve the instrumentation output and machine-readable summary beside this document; explain RSS shared-page/double-count limits.
5. **Exercise reuse and isolation.** At the same seat counts compare matching MCP keys for reuse, then vary project, root, credential revision and capability/authorization key and verify required isolation. Include stdio child/pipes and sessions in counts. Grow 1 to 20 and shrink 20 to 1, then verify child/session cleanup, same-key reuse and durable Runtime state.
6. **Review variance and disposition.** Repeat cells if host load or sample spread makes comparisons unstable. Report total and amortized RSS, including incremental RSS against the zero-seat reference, without attributing shared-process RSS to fictional seat processes. Treat the 20% proposal as an investigation trigger only until lead/QA accept it against observed variability. Record structural regressions separately, including default per-seat processes or same-key session multiplication.
7. **Separate proof classes.** Label deterministic provider-fixture evidence, real local MCP evidence, credentialed provider evidence, and manual macOS checks independently. GOAL 13's no-paid-call boundary applies. If a real local server, instrumentation permission, or authorized provider route is unavailable, state the specific gap as unavailable/blocked, never as zero or passed.

## Deferred evidence

The preliminary Runtime-only values above do not establish an accepted footprint baseline, current threshold pass, or GOAL 13 completion. The full measurement remains blocked until all F6 acceptance steps are satisfied, including a controlled local MCP server, the 0/1/5/20-seat matrix, at least five samples per cell, process-tree and file-descriptor measurements, MCP session/connection accounting, and grow/shrink plus isolation evidence. The separate Slice 04 U7 native app/frame workload does not replace these runtime footprint cells.
