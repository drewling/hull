# Slice 03 GOAL 13 footprint baseline

Status: measurement design only. No baseline values are available yet. Run after F5a3/F5b is integrated and the production Runtime facade and observability hooks exist.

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

## Regression proposal

The current architect plan proposes investigating median RSS or file-descriptor growth above 20% against a comparable accepted baseline. This remains a provisional review trigger, not an approved product cap or known noise bound. Establish measurement variability from the first baseline and have lead/QA accept or adjust the trigger before later slices use it. Any new default per-seat process or same-key MCP session multiplication is a structural regression independent of the percentage. Required isolated scopes and real tool children remain itemized, not suppressed.

## Deferred evidence

This document does not establish current RSS, process, connection, or file-descriptor values. It does not claim a threshold pass. Execution is blocked until the F5a3/F5b runtime path and diagnostic contract are integrated. The separate Slice 04 U7 native app/frame workload does not replace these runtime footprint cells.
