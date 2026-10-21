# Slice 03 GOAL 13 footprint baseline

Status: a Runtime-only measurement harness is being added under `crates/runtime/examples/f6-footprint.rs`; no accepted baseline values are available yet. This harness does not replace the full production Runtime/MCP acceptance matrix below.

## Runtime-only harness scope

The harness is invoked from the repository root with `cargo run -p hull-runtime --example f6-footprint -- --run`. It opens a temporary real SQLite Store and the public Runtime in one process, using an in-process deterministic provider fixture and no UI, external provider, MCP server, or credentials. It samples a zero-owner coordinator reference and logical owner/task workloads of 1, 5, and 20. Each cell has three 20-second observation windows. The nonzero workloads include a quiet live Runtime window and an active window with every provider stream held open by the fixture for the observation interval.

The JSON-lines output records a UTC window-start timestamp, Store-plus-Runtime construction time (`runtime_startup_ms`), process peak RSS from the local `ps` utility, and CPU-time delta as percent of one logical core. It prints per-cell median and range summaries. The zero-owner row is only a quiet coordinator reference because an active provider run necessarily has an owner/task. “Quiet” is a live Runtime with no submitted work, not durable F5b dormancy. The owner/task count is a workload proxy because the current public Runtime API has no persisted seat-roster creation surface.

This is a reproducible, bounded Runtime-only comparison harness, not the final production footprint baseline. It does not measure UI, MCP children/sessions, per-process FD, or durable dormant resource release. Keep those full-matrix items below marked pending until their owner APIs and instrumentation are available. Unsupported RSS/CPU instrumentation must fail with an explicit error rather than emit zero.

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
- Preserve raw samples and a machine-readable summary with the baseline report. The current harness is an explicitly authorized Runtime-only example, not a production launcher. Full MCP/child-process instrumentation and lifecycle acceptance remain pending.

The initial harness described above only supports the Runtime-only cells and metrics it prints. Do not present those measurements as a complete F6 production baseline or as evidence for the still-pending MCP, child-process, descriptor, dormancy, or UI requirements.

## Regression proposal

The current architect plan proposes investigating median RSS or file-descriptor growth above 20% against a comparable accepted baseline. This remains a provisional review trigger, not an approved product cap or known noise bound. Establish measurement variability from the first baseline and have lead/QA accept or adjust the trigger before later slices use it. Any new default per-seat process or same-key MCP session multiplication is a structural regression independent of the percentage. Required isolated scopes and real tool children remain itemized, not suppressed.

## F6 execution gate and evidence checklist

This checklist defines the full production footprint baseline, not the narrower Runtime-only harness above. Report the harness's observed values with its scope and limitations, but do not claim full F6 completion until the production Runtime lifecycle, MCP topology and remaining instrumentation are covered.

1. **Pin the run.** Record the merged candidate SHA, macOS version/architecture, Rust toolchain, build profile, host load/power conditions, instrumentation versions and exact commands. Confirm the accepted runtime and MCP launch/ready/teardown interface with their owners. Do not create a guessed CLI or alter implementation-owned manifests from QA.
2. **Fix the workload.** Create real projects/seats through the public Runtime path using real SQLite. Use the same bounded scripted provider stream, transcript/history size, output duration, active concurrency, local MCP server, endpoint/transport and pooling-key layout at every seat count. Keep all credentials out of logs and evidence.
3. **Establish the reference and cells.** Measure the zero-seat coordinator reference, then 1/5/20 seats in both states. For active samples, wait at a deterministic barrier until every seat has an acknowledged in-progress stream. For idle samples, use the configured Runtime idle timeout, record the exact configuration source/value once F5b freezes it, and observe durable dormancy/resource release. Until then, that setting remains an explicit F5b dependency, not a guessed default. Warm shared connections consistently and apply the same documented settle interval.
4. **Capture, do not summarize away.** Save every timestamped raw sample and sample error. For each cell report median and range for coordinator RSS, child RSS, observed process-tree RSS, process count/PIDs, open MCP sessions/connections by key and file descriptors per process and total. Preserve the instrumentation output and machine-readable summary beside this document; explain RSS shared-page/double-count limits.
5. **Exercise reuse and isolation.** At the same seat counts compare matching MCP keys for reuse, then vary project, root, credential revision and capability/authorization key and verify required isolation. Include stdio child/pipes and sessions in counts. Grow 1 to 20 and shrink 20 to 1, then verify child/session cleanup, same-key reuse and durable Runtime state.
6. **Review variance and disposition.** Repeat cells if host load or sample spread makes comparisons unstable. Report total and amortized RSS, including incremental RSS against the zero-seat reference, without attributing shared-process RSS to fictional seat processes. Treat the 20% proposal as an investigation trigger only until lead/QA accept it against observed variability. Record structural regressions separately, including default per-seat processes or same-key session multiplication.
7. **Separate proof classes.** Label deterministic provider-fixture evidence, real local MCP evidence, credentialed provider evidence, and manual macOS checks independently. GOAL 13's no-paid-call boundary applies. If a real local server, instrumentation permission, or authorized provider route is unavailable, state the specific gap as unavailable/blocked, never as zero or passed.

## Deferred evidence

This document does not yet establish accepted baseline RSS, process, connection, or file-descriptor values, and it does not claim a threshold pass. The Runtime-only harness can produce preliminary process RSS, CPU-time and Runtime-construction timing for its documented fixture workload. Full production evidence remains pending the F5a3/F5b runtime path and complete diagnostic contract. The separate Slice 04 U7 native app/frame workload does not replace these Runtime footprint cells.
