# Slice 03 GOAL 13 footprint baseline

Status: no accepted GOAL 13 baseline exists. The production Runtime facade and CLI idle coordinator are now available. QA passed artifact and provenance checks for two distinct scoped split-path five-sample matrices captured on 2026-10-31. Their separately pinned runs are recorded below and are not combined. They are useful production-path evidence, not completion of the full GOAL 13 contract.

## Acceptance matrix

Exercise these six seat/state cells through the production Runtime facade, or document an agreed split when a production host path differs:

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
- Preserve raw samples and a machine-readable summary with the baseline report. The `f6_footprint` runner includes a split-path production matrix. Active cells use the Runtime facade and idle cells use the production `hull` CLI. Re-run it with `--measure --samples 5 --hull-bin PATH --idle-after-seconds 10` through `scripts/f6-footprint-matrix`, which pins the source and binaries and preserves raw output. This is not a unified host-path or desktop baseline, and it does not close GOAL 13.

## Runtime diagnostics

The Runtime emits correlated `runtime.run`, `runtime.provider_call`, `runtime.tool`, and `runtime.hook` spans. The CLI, desktop app, and `f6_footprint` example install the shared stderr subscriber at startup. Set `RUST_LOG` to adjust filtering; the default enables Hull Runtime, provider, and MCP targets at info level. CLI diagnostics stay on stderr so JSON and JSONL responses on stdout remain machine-readable. Span fields are identifiers and bounded outcome classes only. Prompts, provider responses, tool arguments/results, hook commands, credentials, endpoints, and auth headers are not tracing fields.

The `f6_footprint` runner accepts `--samples N`; the default remains three to preserve the original smoke's six observations (three idle and three active). `--smoke --samples 1` is a short implementation check, not the comparable smoke. `--measure --samples 5` captures the broader split-path matrix described below. Each observation records coordinator RSS and CPU, sampled process-tree and child RSS, process count/PIDs, and descriptor counts for the runner and discovered descendants. RSS values are summed resident sizes and may double-count shared pages. Descriptor counts use `lsof`; unavailable instrumentation is printed as `unavailable`, not zero.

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

### C16 checkpoint, 2026-10-26

These are intermediate Runtime-only checkpoint observations, not a comparable trend, product threshold result, final post-pass matrix, or GOAL 13 acceptance. The current loaded checkpoint used source `989b9c2e1b6ef1e3845a566685dd68589e7a2704` and binary `~/.hull-target/debug/examples/f6_footprint`, SHA-256 `94c31a5d5b79ccf5eacb71672ac61431c64d5d40213c0802d5567f17b0a91e29`. A later fleet build rewrote the shared target binary after these observations, so that later binary hash is not the measured artifact. `HULL_DATA_DIR`, `HULL_REAL_PROVIDER_AUTH_DIR`, `OPENAI_API_KEY`, and `ANTHROPIC_API_KEY` were unset. The existing fixture harness used unique temporary SQLite roots; no desktop UI, launcher, user data, or external provider was involved.

The five-repeat matrix below is a separately recorded historical run, not a measurement from the current binary. Its raw log is `~/.jcode/scratch/c16-harness-capability/intermediate-full-matrix-5x.log`; a verifier confirmed 40 rows, five per 0/1/5/20-seat idle/active cell, 18 fields per row, and available FD readings. Its recorded source was `629ec9e8856ed168495babcb8644d3060f0a97dc`, binary SHA-256 `1616de49a038dbc2a6a3c1eb1f35542270008651ccd650a0523a87e51c76ff71`, with `0cc92bff4d54202a81f36e353dbe264d34231006` as an `origin/main` ancestor. That provenance was preserved in the scheduled-run record, not a standalone file in the original scratch directory. This limitation and the source/binary difference mean these historical statistics must not be combined with the current checkpoint as one series.

| Seats | State | n | Median tree RSS start KiB (range) | Median tree RSS end KiB (range) | Child RSS start/end KiB | Processes | FD start/end |
|---:|---|---:|---:|---:|---:|---:|---:|
| 0 | idle | 5 | 18,720 (17,936-18,800) | 18,720 (18,352-18,784) | 0 / 0 | 1 | 21 / 21 |
| 0 | active | 5 | 18,880 (18,864-18,928) | 18,832 (18,816-18,880) | 0 / 0 | 1 | 21 / 21 |
| 1 | idle | 5 | 19,520 (19,520-19,520) | 19,472 (19,472-19,472) | 0 / 0 | 1 | 21 / 21 |
| 1 | active | 5 | 21,936 (21,648-21,968) | 21,856 (21,568-21,888) | 0 / 0 | 1 | 21 / 21 |
| 5 | idle | 5 | 21,920 (21,920-21,936) | 21,872 (21,872-21,888) | 0 / 0 | 1 | 21 / 21 |
| 5 | active | 5 | 22,416 (22,320-22,432) | 22,016 (22,000-22,032) | 0 / 0 | 1 | 21 / 21 |
| 20 | idle | 5 | 22,112 (22,112-22,304) | 22,064 (22,064-22,064) | 0 / 0 | 1 | 21 / 21 |
| 20 | active | 5 | 24,336 (23,136-24,336) | 22,736 (22,592-22,736) | 0 / 0 | 1 | 21 / 21 |

The current binary was then run under explicitly recorded host load, as allowed for an intermediate checkpoint. The matrix ran `--measure --samples 1` from 16:51:06 to 16:54:31 UTC. Host load averages in sampled `uptime` readings ranged 25.97-42.34; active `rustc` processes overlapped the run, with observed CPU readings up to 383% and 74.7%. The raw rows are `~/.jcode/scratch/c16-checkpoint-654/loaded-matrix-one-repeat.log`; load/process observations are in `loaded-matrix-one-repeat-activity.log`. The loaded data are intentionally not treated as comparable to the historical matrix.

| Seats | State | n | Tree RSS start -> end KiB | Child RSS start -> end KiB | Processes | FD start -> end |
|---:|---|---:|---:|---:|---:|---:|
| 0 | idle | 1 | 17,712 -> 18,064 | 0 -> 0 | 1 | 16 -> 16 |
| 0 | active | 1 | 18,432 -> 18,400 | 0 -> 0 | 1 | 16 -> 16 |
| 1 | idle | 1 | 19,056 -> 17,440 | 0 -> 0 | 1 | 16 -> 16 |
| 1 | active | 1 | 19,392 -> 19,344 | 0 -> 0 | 1 | 16 -> 16 |
| 5 | idle | 1 | 19,904 -> 19,216 | 0 -> 0 | 1 | 16 -> 16 |
| 5 | active | 1 | 20,352 -> 17,056 | 0 -> 0 | 1 | 16 -> 16 |
| 20 | idle | 1 | 20,224 -> 18,720 | 0 -> 0 | 1 | 16 -> 16 |
| 20 | active | 1 | 21,232 -> 20,688 | 0 -> 0 | 1 | 16 -> 16 |

The same binary's `--smoke --samples 3` and `--mcp-cycle` also completed while compiler load was present; see `~/.jcode/scratch/c16-checkpoint-654/loaded-smoke-three.log`, `loaded-mcp-cycle.log`, and `loaded-smoke-mcp-activity.log`. The smoke's six one-seat samples (idle then active) recorded runner/tree RSS start -> end of 16,560 -> 16,752; 17,216 -> 17,296; 17,440 -> 17,376 KiB (idle), and 19,504 -> 17,088; 19,520 -> 17,408; 19,824 -> 17,344 KiB (active). Each observed one process, zero child RSS, and 16 descriptors at both endpoints. Compiler overlap and high host load make these smoke values loaded checkpoint evidence, not a clean comparable series.

The MCP cycle used a held post-tool-response barrier and sampled active work at 1 -> 20 -> 1. Tree RSS was 69,440 / 72,112 / 72,560 KiB; runner RSS was 23,472 / 26,128 / 26,576 KiB, and child RSS was 45,968 / 45,984 / 45,984 KiB. Each stage observed three processes and 30 descriptors total (per-process 20 + 5 + 5). Project A made 22 tool calls across one fixture-server startup; project B made one call with its own single startup. Both children exited. This validates the local fixture's held-stage sampling, reuse, and project isolation path, not every production pooling key or the full GOAL 13 workload.

The earlier clean-window loop made 23 preflight aborts because it over-classified Cargo wrappers, including queued/sleeping processes; no measurement rows were accepted from that loop. Its status and activity logs remain in `~/.jcode/scratch/c16-checkpoint-654/`. It was stopped rather than continuing unproductive retries. A future comparable run should distinguish active compiler/linker CPU overlap from queued wrappers and brief formatting commands, and report any remaining load instead of silently discarding samples.

### C16 scoped split-path measurement, 2026-10-28

This completed matrix has five samples in each of eight groups, 40 rows total. Main-lead and the architect approved active Runtime-facade cells plus idle production CLI lifecycle cells. It is scoped production-path evidence, not an accepted GOAL 13 baseline. The two host paths are not apples-to-apples, this does not prove concurrent CLI wake dispatch, and it does not measure the desktop app.

The pinned candidate source HEAD was `217634516c70d4b0eb11db41b2720a3707bcf6ea`, with a recorded uncommitted correction to matched reference setup. Changed source SHA-256: `6bb90997b32ae9f7379f6729928adb098c3fbc3e1a53810e26be5be61e488ecd`; worktree diff SHA-256: `21902d01eff99c839de334c5ebfe31dd1ad6e255b6d91053b27cf76c9f8d05b4`. CLI SHA-256: `890f47c029cef1a467d741a1ae5d90e60a6b2681f66505c15a594163e2a4f287`. Runner SHA-256: `5d84775ef4035729573270ed21e6d39bb83a549baf2058b3019d6e182594b1da`. Strict Runtime Clippy, full Runtime tests, and both binary builds passed on the exact worktree before pinning.

Raw CSV, stderr, CPU samples, before/after host snapshots, candidate provenance, and exit status are preserved at `/Users/light/.jcode/scratch/hull-c16-probe-217634516c70d4b0eb11db41b2720a3707bcf6ea/measure-20261028-1038/`. The run exited 0. Each sample window was about 20 seconds. Active Runtime rows held N admitted provider streams, made N local MCP fixture calls, and drained successfully. Each production CLI idle row observed N durable seats, N naturally Dormant lifecycle rows, N released owners, the configured 10-second timeout, MCP drain markers, and successful owner reacquisition after reopening. These are observed behaviors, not inferred from an idle process.

| Seats / state | Host path | Startup ms median (range) | Coordinator RSS start KiB median (range) | Child RSS start KiB median (range) | Tree RSS start KiB median (range) | Tree RSS end KiB median (range) | Processes | FD total |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 0 / active reference | Runtime facade | 183.652 (163.606-306.995) | 28,848 (24,272-29,792) | 23,232 (23,104-23,600) | 52,096 (47,584-52,896) | 48,640 (46,304-52,432) | 2 | 27 |
| 1 / idle reference | Production CLI | 305.007 (138.333-1,136.852) | 29,744 (26,768-29,776) | 23,072 (10,064-23,680) | 52,816 (36,832-53,360) | 52,752 (36,832-53,392) | 2 | 25 |
| 1 / idle | Production CLI | 141.002 (136.321-166.594) | 29,728 (29,632-29,792) | 22,992 (22,896-23,232) | 52,752 (52,544-52,896) | 52,752 (52,624-52,928) | 2 | 25 |
| 1 / active | Runtime facade | 494.828 (481.981-524.099) | 30,528 (30,320-30,592) | 22,912 (22,896-23,104) | 53,488 (53,232-53,632) | 53,392 (53,168-53,536) | 2 | 27 |
| 5 / idle | Production CLI | 168.312 (139.240-218.983) | 29,680 (26,560-29,968) | 22,928 (5,456-23,168) | 52,752 (32,016-52,896) | 52,752 (32,016-52,896) | 2 | 25 |
| 5 / active | Runtime facade | 534.993 (522.693-551.374) | 31,072 (30,960-31,168) | 22,912 (22,880-23,088) | 54,048 (53,872-54,096) | 53,584 (37,520-53,760) | 2 | 27 |
| 20 / idle | Production CLI | 141.912 (138.804-168.110) | 29,952 (29,904-30,016) | 22,944 (22,848-23,152) | 52,896 (52,848-53,088) | 52,896 (52,864-53,088) | 2 | 25 |
| 20 / active | Runtime facade | 846.054 (810.369-895.301) | 33,168 (32,672-33,712) | 23,104 (23,008-23,216) | 56,336 (55,744-56,912) | 54,656 (44,736-55,280) | 2 | 27 |

Process count was two throughout each group, including one stdio fixture child. FD totals were 25 for idle and 27 for active observations; per-PID readings are retained in the CSV. RSS is summed resident size and can double-count shared pages. Child RSS and tree RSS end ranges include unusually low samples despite the steady process count, so preserve them as measurements, not a steady-state child-footprint claim. The runner records MCP starts, drains, and calls, but does not expose a reliable per-key open-session count.

Host conditions: 10 logical CPUs. The pre-run snapshot showed three unrelated Hull app processes at 0% CPU and a Cargo/rustc compile briefly active; those apps were left untouched. Continuous CPU samples recorded 338 unique observations, mean idle 59.97%, median idle 63.44%, p05 34.73%, p95 69.43%, and a 1.23% idle minimum during the external compiler overlap. The 1/5/20 seat-specific groups started after that observed spike. Some early reference samples overlapped compiler activity, and the one-seat idle reference includes a 1,136.852 ms startup outlier. Treat reference timing comparisons as uncertain. No Hull app was closed to create the test window. The matrix finished by 11:05Z and the timing window was released.

Remaining GOAL 13 gaps: one production host path across active and idle states, desktop/app workload, per-key session/connection accounting, credential/root/capability isolation, and same-run 1-to-20-to-1 active growth/shrink with cleanup and reuse. This run does not evaluate the provisional 20% trigger, establish an accepted threshold, or close GOAL 13. Compare scaling only within each path.

The earlier clean-window loop made 23 preflight aborts because it over-classified Cargo wrappers, including queued/sleeping processes; no measurement rows were accepted from that loop. Its status and activity logs remain in `~/.jcode/scratch/c16-checkpoint-654/`. It was stopped rather than continuing unproductive retries. A future comparable run should distinguish active compiler/linker CPU overlap from queued wrappers and brief formatting commands, and report any remaining load instead of silently discarding samples.

### B10 failure-path trace check

On source `989b9c2e`, reviewer-verified tests `provider_failure_is_persisted_without_a_transcript` and `public_bounded_process_rejects_output_over_limit` exercised provider and tool failure paths with the production subscriber. Eight correlated trace lines linked run/attempt IDs across provider/tool boundaries, included a tool-call ID and bounded error/outcome classes, and omitted payload literals. Logs are `~/.jcode/scratch/b10-provider-failure.log` and `~/.jcode/scratch/b10-tool-failure.log`; a scan found none of the known test sentinels. This is narrow provider/tool failure-path evidence, not proof for failed hooks or every operational boundary.

## Harness capability and current limits

The example plans 0/1/5/20-seat idle/active cells. `--smoke --samples 1` quickly validates instrumentation. `--mcp-cycle` separately exercises local stdio MCP lifecycle and the 1→20→1 active-workload reuse/isolation path. The 2026-10-28 split matrix adds natural production CLI dormancy and Runtime-facade active streams, but does not combine those paths or establish desktop/app footprint.

Do not mark any GOAL 13 row complete from these harness-capability checkpoints or the scoped split matrices alone. The historical matrix, loaded checkpoints, 2026-10-28 run, repaired MCP cycle, and separate 3dfaca and 43cb 2026-10-31 matrices are distinct evidence runs and must not be mixed into one series.

## Regression proposal

The current architect plan proposes investigating median RSS or file-descriptor growth above 20% against a comparable accepted baseline. This remains a provisional review trigger, not an approved product cap or known noise bound. Establish measurement variability from the first baseline and have lead/QA accept or adjust the trigger before later slices use it. Any new default per-seat process or same-key MCP session multiplication is a structural regression independent of the percentage. Required isolated scopes and real tool children remain itemized, not suppressed.

## F6 execution gate and evidence checklist

The example is the existing QA runner. Production Runtime facade, CLI idle/dormancy behavior, lifecycle initialization, and instrumentation are now present and the split path has been measured. Do not report that result as GOAL 13 acceptance until the remaining combined-host, desktop, and MCP isolation requirements are satisfied.

1. **Pin the run.** Record the merged candidate SHA, macOS version/architecture, Rust toolchain, build profile, host load/power conditions, instrumentation versions and exact commands. Confirm the accepted runtime and MCP launch/ready/teardown interface with their owners. Do not create a guessed CLI or alter implementation-owned manifests from QA.
2. **Fix the workload.** Create real projects/seats through the public Runtime path using real SQLite. Use a bounded scripted provider stream, fixed transcript/history size, and a controlled local MCP server. For active samples, hold acknowledged streams at a barrier. The measured split uses the Runtime facade for active samples and the production CLI host for idle samples, so report the different path and do not combine their numbers as one coordinator curve. Keep all credentials out of logs and evidence.
3. **Establish the reference and cells.** Measure a zero-seat coordinator reference and 1/5/20 seats in both states. For active samples, wait at a deterministic barrier until every seat has an acknowledged in-progress stream. For idle samples, use the production CLI's configured timeout and observe durable dormancy/resource release. The 2026-10-28 run used 10 seconds. Warm shared connections consistently and apply the same documented settle interval within each host path.
4. **Capture, do not summarize away.** Save every timestamped raw sample and sample error. For each cell report median and range for coordinator RSS, child RSS, observed process-tree RSS, process count/PIDs, open MCP sessions/connections by key and file descriptors per process and total. Preserve the instrumentation output and machine-readable summary beside this document; explain RSS shared-page/double-count limits.
5. **Exercise reuse and isolation.** At the same seat counts compare matching MCP keys for reuse, then vary project, root, credential revision and capability/authorization key and verify required isolation. Include stdio child/pipes and sessions in counts. Grow 1 to 20 and shrink 20 to 1, then verify child/session cleanup, same-key reuse and durable Runtime state. The separate `--mcp-cycle` smoke is not this combined matrix proof.
6. **Review variance and disposition.** Repeat cells if host load or sample spread makes comparisons unstable. Report total and amortized RSS, including incremental RSS against the zero-seat reference, without attributing shared-process RSS to fictional seat processes. Treat the 20% proposal as an investigation trigger only until lead/QA accept it against observed variability. Record structural regressions separately, including default per-seat processes or same-key session multiplication.
7. **Separate proof classes.** Label deterministic provider-fixture evidence, real local MCP evidence, credentialed provider evidence, and manual macOS checks independently. GOAL 13's no-paid-call boundary applies. If a real local server, instrumentation permission, or authorized provider route is unavailable, state the specific gap as unavailable/blocked, never as zero or passed.

### Repaired MCP fixture-cycle rerun, 2026-10-31

The earlier local `--mcp-cycle` attempt on source `76c0bc21ccb9f02eb39fb270df26a6b9b9c164ed` failed at `grow-1` with `Store(SeatNotFound)` because its owner seats were not durable. The fixture now creates the required seats through `RuntimeCommand::CreateSeat`. Strict Runtime Clippy and the locked debug example build passed; the rerun started at 2026-10-31T06:47:47.309400Z and exited 0. It used a dirty worktree: `f6_footprint.rs` SHA-256 `b6d6067917061a77e3ffd9ccf6515cf0b0d859d11b24e27083b816fa43af0646` and `mcp_cycle.rs` SHA-256 `c9f7453ccb355ff14b9ec5ad6f18f14ed3337ba2920089cbb027aef98ed45fdf`. Do not identify this as a clean committed candidate.

At the held-response barriers, grow-1, grow-20, and shrink-1 observed 1, 20, and 1 active work items. Process-tree RSS was 78,048, 81,248, and 81,632 KiB; child RSS was 49,120 KiB at each stage. All stages observed three processes and 168 descriptors (66 runner, 51 per fixture server). Project A logged 22 tool calls with one server start; project B logged one call with its own one server start. Shutdown markers confirmed both servers exited. Runner SHA-256 was `fa89dfd4f7a8d79adcca236511def2e70f58a734a9f8c5aa9b52326e07b37206`. Full stdout/stderr, build logs, provenance, source hashes, and retained fixture artifacts are at `/Users/light/.jcode/scratch/hull-footprint-mcp-cycle-76c0bc21ccb9-repaired-20261031T064717Z/`. This validates the deterministic local fixture path only, not desktop readiness, per-key counts, or root/auth/capability isolation.

## Deferred evidence

The preliminary values and the 2026-10-28 and 2026-10-31 split-path runs do not establish an accepted footprint baseline, current threshold pass, or GOAL 13 completion. The remaining proof includes one production host path across active and idle states, desktop/app workload, MCP session/connection accounting by key, grow/shrink plus isolation evidence, and the separate Slice 04 U7 native app/frame workload. The app workload does not replace Runtime footprint cells.

### Slice 13 split-path rerun, 2026-10-31

This is a five-sample rerun of the 1/5/20-seat matrix plus its two path references: 40 observations across eight groups. The active groups use the Runtime facade with a deterministic fake provider and local stdio MCP fixture. Idle groups use the production `hull` CLI and its natural dormancy lifecycle. These are different host paths, not one coordinator curve, and neither path is the desktop app or launcher. QA independently passed the artifact and provenance checks. This is not GOAL 13 acceptance.

The candidate source was `3dfaca48c5061d67e5265924320cba801339dd80` on `fix/slice13-footprint-matrix-20261031`, with a clean worktree at measurement time. The debug `hull` and `f6_footprint` binaries passed the build and matrix commands with exit status 0. Their SHA-256 values were respectively `bb75df41beb3810bdb33b137bae192b74bb4ce8a3f738c217589b2ac5c07b637` and `8b6d403c9d7c0849453d9c70031275d3eb61fc74a99f34d7bfbee37f6394fe3f`; the before/after binary hashes matched. The run used macOS 27.2 on arm64, Rust 1.99.1, debug profile, five samples per cell, a 10-second idle timeout, and approximately 20-second observation windows. Pre/post snapshots reported 10 logical CPUs, AC power at 100%, and load averages of 3.38/5.27/5.40 and 3.42/4.17/4.14. These are snapshots, not continuous host-load measurements.

Raw artifacts are preserved at `~/.jcode/scratch/hull-footprint-3dfaca48c506-20261031T031122Z/`. `observations.csv` SHA-256 is `44a85019ecebac8d818269e00b8490409c148ebc14f3451d227960d33b88dd8d`; `provenance.txt` SHA-256 is `b37b5b665b5f76f65acfd8ab1b49bcc45eabd43f92965c40cedc564218236784`. The provenance records the commands, toolchain, workload, host snapshots, binary hashes, and limitations. SQLite lifecycle reads use a normal WAL-aware open with `PRAGMA query_only=ON` and fixed SELECT statements against disposable fixture databases only. `query_only` is not OS-level read-only and may create, recover, checkpoint, or clean WAL/SHM sidecars. No user database or paid/remote provider was used.

| Seats / state | Host path | Startup ms median (range) | Coordinator RSS start KiB median (range) | Child RSS start KiB median (range) | Tree RSS start KiB median (range) | Tree RSS end KiB median (range) | Processes | FD total start/end |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 0 / active reference | Runtime facade | 145.672 (140.019-176.476) | 31,008 (25,344-31,696) | 24,592 (24,496-24,816) | 55,680 (49,936-56,208) | 55,472 (50,256-56,144) | 2 | 117 / 117 |
| 1 / idle reference | Production CLI | 160.948 (134.668-925.204) | 31,984 (31,920-32,096) | 24,432 (24,400-24,560) | 56,480 (56,352-56,624) | 56,480 (56,352-56,640) | 2 | 115 / 115 |
| 1 / idle | Production CLI | 135.738 (133.343-162.823) | 32,064 (31,872-32,144) | 24,464 (24,416-24,736) | 56,528 (56,352-56,880) | 56,480 (48,032-56,896) | 2 | 115 / 115 |
| 1 / active | Runtime facade | 487.113 (474.055-493.148) | 32,864 (32,656-32,864) | 24,544 (24,448-24,704) | 57,408 (57,104-57,552) | 57,312 (57,008-57,456) | 2 | 117 / 117 |
| 5 / idle | Production CLI | 135.795 (135.693-162.390) | 31,984 (28,656-32,032) | 24,464 (7,632-24,592) | 56,480 (36,288-56,560) | 56,480 (36,304-56,560) | 2 | 115 / 115 |
| 5 / active | Runtime facade | 555.353 (534.270-572.413) | 33,600 (33,504-33,648) | 24,576 (24,432-24,816) | 58,176 (58,080-58,336) | 57,552 (41,120-57,808) | 2 | 117 / 117 |
| 20 / idle | Production CLI | 136.018 (134.558-187.015) | 32,016 (29,664-32,176) | 24,464 (7,952-24,592) | 56,592 (37,616-56,656) | 56,528 (37,472-56,672) | 2 | 115 / 115 |
| 20 / active | Runtime facade | 869.208 (849.436-890.720) | 35,600 (34,992-36,160) | 24,496 (24,384-24,768) | 60,064 (59,760-60,656) | 58,128 (39,696-58,368) | 2 | 117 / 117 |

The six RSS drops QA identified remain in the CSV without filtering: 1/idle sample 2, tree 56,352 to 48,032 KiB and child 24,480 to 17,680 KiB; 5/active sample 3, tree 58,128 to 45,040 KiB and child 24,528 to 12,048 KiB; 5/active sample 5, coordinator 33,504 to 29,456 KiB, tree 58,240 to 41,120 KiB, and child 24,736 to 11,664 KiB; 20/idle sample 4, tree 56,592 to 44,240 KiB and child 24,592 to 13,584 KiB; 20/active sample 1, tree 59,760 to 41,952 KiB and child 24,768 to 9,360 KiB; and 20/active sample 2, tree 60,656 to 39,696 KiB and child 24,496 to 7,200 KiB. Process count remained 2 to 2 in every observation. RSS is summed resident size and can double-count shared pages.

Within-path median tree RSS end rose from 1 to 20 seats by 48 KiB (0.085%) for idle CLI and 816 KiB (1.424%) for active Runtime. The corresponding FD totals were unchanged within each path: 115 idle and 117 active. These are observed scaling deltas, not budget passes. No approved absolute memory budget or accepted comparable baseline exists. The documented 20% value remains a provisional review trigger and was not applied as a pass/fail threshold. The matrix therefore sets no final memory budget. Idle CLI has no zero-seat control. For active Runtime, the 0-seat reference tree RSS end median was 55,472 KiB; observed tree RSS end divided by seat count was 57,312, 11,510.4, and 2,906.4 KiB per seat at 1/5/20 seats. Increment above that reference divided by seats was 1,840, 416, and 132.8 KiB per seat. These are amortized observations of the shared process tree, not attributable per-seat memory or product caps.

The smallest next acceptance step is a one-seat smoke launched through the actual desktop/launcher host that exercises both idle and active states and reports open MCP sessions/connections by pooling key. Once that same host path and metric are observable, expand to 1/5/20 and complete the required isolation and grow/shrink checks. The current runner records MCP lifecycle events but cannot report reliable per-key open-session counts. The separate Slice 04 U7 native app/frame workload remains distinct.

### Slice 13 split-path matrix, 43cb, 2026-10-31

This is a distinct run from the directory timestamped `2026-10-31T06:55:07Z`, with five samples of the 1/5/20-seat matrix plus its two path references: 40 observations across eight groups. The active groups use the Runtime facade with a deterministic fake provider and local stdio MCP fixture. Idle groups use the production `hull` CLI and natural dormancy. QA independently verified the raw artifact and provenance, including per-row active barriers and idle dormancy/reacquisition markers. These are different host paths, not one coordinator curve. Neither exercises the desktop/launcher host. This scoped evidence does not establish GOAL 13 acceptance.

The pinned source was `43cb356b76cc8fe9bdae4ea521b4b0a73053fd2a` on `fix/slice13-footprint-acceptance-20261031`, with a clean worktree. The build and matrix both exited 0. The debug `hull` SHA-256 was `3a70dcc98978f25191efd96f57866cb3b9d628c1833276d97cf635f468bbe1c1`; the `f6_footprint` runner SHA-256 was `fa89dfd4f7a8d79adcca236511def2e70f58a734a9f8c5aa9b52326e07b37206`. Before/after binary hashes matched. The run used macOS 27.2 on arm64, Rust and Cargo 1.99.1, debug profile, five samples per cell, and a 10-second idle timeout.

At a later verification on `2026-10-31T08:26:01Z`, the shared target paths had modification times `2026-10-31T08:20:54Z` (`hull`) and `2026-10-31T08:20:55Z` (runner), after this run. Their then-current hashes were `c804854e729728f57bd9c20c76f1b94687616c8404e71a5624a92c3de6fb71cd` and `10b2b2cb2ea74783dc93638d6be7b3cf95289675d3bfd02d566ea211c33db449`, so the current shared-target files are not the measured binaries. The run-pinned hashes above remain those in the provenance; the matrix was not rerun.

Raw artifacts are preserved at `/Users/light/.jcode/scratch/hull-footprint-43cb356b76cc-20261031T065507Z/`. `observations.csv` SHA-256 is `5a33d355afba0a9cebe2f5bd8c7c02f40c5b2a06b62edadbe73416192ca72509`; `provenance.txt` SHA-256 is `c513496bd42bacfafc3432679087df1e67e5861c0c56761eb7ef9748b825fd35`. SQLite lifecycle reads used a normal WAL-aware open with `PRAGMA query_only=ON` and fixed SELECT statements against disposable fixture databases only. `query_only` is not OS-level read-only and may create, recover, checkpoint, or clean WAL/SHM sidecars. No user database or paid/remote provider was used.

| Seats / state | Host path | Startup ms median (range) | Coordinator RSS start KiB median (range) | Child RSS start KiB median (range) | Tree RSS start KiB median (range) | Tree RSS end KiB median (range) | Processes | FD total start/end |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 0 / active reference | Runtime facade | 143.337 (137.744-152.609) | 28,096 (25,248-28,240) | 24,560 (24,448-24,736) | 52,784 (49,840-52,832) | 52,720 (50,016-52,768) | 2 | 117 / 117 |
| 1 / idle reference | Production CLI | 139.724 (138.668-833.609) | 29,648 (29,536-29,776) | 24,560 (24,416-24,816) | 54,144 (54,112-54,592) | 54,144 (54,128-54,592) | 2 | 115 / 115 |
| 1 / idle | Production CLI | 138.244 (137.580-140.395) | 29,616 (29,520-29,696) | 24,560 (24,448-24,960) | 54,144 (54,128-54,576) | 54,176 (54,032-54,576) | 2 | 115 / 115 |
| 1 / active | Runtime facade | 477.913 (466.747-498.688) | 30,528 (30,304-30,528) | 24,544 (24,448-24,672) | 55,072 (54,768-55,200) | 54,976 (54,672-55,104) | 2 | 117 / 117 |
| 5 / idle | Production CLI | 140.063 (135.305-167.595) | 29,712 (29,632-29,856) | 24,576 (24,448-25,424) | 54,272 (54,096-55,200) | 54,272 (54,096-55,232) | 2 | 115 / 115 |
| 5 / active | Runtime facade | 531.880 (522.965-541.553) | 31,248 (31,088-31,360) | 24,688 (24,560-24,976) | 55,936 (55,648-56,336) | 55,456 (55,152-55,712) | 2 | 117 / 117 |
| 20 / idle | Production CLI | 138.878 (134.702-139.218) | 29,888 (29,792-29,888) | 24,560 (24,416-24,608) | 54,368 (54,272-54,496) | 54,368 (54,272-54,512) | 2 | 115 / 115 |
| 20 / active | Runtime facade | 845.383 (813.746-890.418) | 33,872 (32,720-33,920) | 24,512 (24,416-24,592) | 58,368 (57,232-58,480) | 56,560 (56,288-56,640) | 2 | 117 / 117 |

The table is recomputed from the retained CSV. Process count stayed at two in every sample, including one stdio fixture child. FD totals stayed at 115 for idle CLI and 117 for active Runtime observations. RSS is summed resident size and can double-count shared pages. The 833.609 ms startup in the idle-reference group is retained; timing comparisons involving that reference are uncertain. Within-path median tree RSS end rose from 1 to 20 seats by 192 KiB (0.354%) for idle CLI and 1,584 KiB (2.881%) for active Runtime. These are observed deltas, not budget passes. Idle CLI has no zero-seat control. For active Runtime, the 0-seat reference tree RSS end median was 52,720 KiB; observed tree RSS end divided by seat count was 54,976, 11,091.2, and 2,828 KiB per seat at 1/5/20 seats. Increment above that reference divided by seats was 2,256, 547.2, and 192 KiB per seat. These are amortized shared-process observations, not attributable per-seat memory or product caps.

This run records MCP lifecycle activity but not reliable open-session counts by pooling key, and it does not prove `McpSessionPool` reuse or isolation behavior. Do not infer that pool deletion is safe from this matrix. Same-key reuse and project/root/auth isolation still require direct evidence and owner/architect review. No approved absolute memory budget exists; the 20% value remains a provisional review trigger and was not applied as pass/fail.

#### Separate desktop App Launch trace, 2026-10-31

This is separate from both split-path matrices. The desktop smoke was seeded at `2026-10-31T06:11:52Z` from source `76c0bc21ccb9f02eb39fb270df26a6b9b9c164ed`. The `readiness.trace` bundle is preserved at `/Users/light/.jcode/scratch/slice13-host-smoke-20261031T0615Z.b2SQYR/readiness.trace`. The App Launch recording was configured for 120 seconds and completed with an xctrace sampling-period warning. The selected `thread-state.xml` export's main-thread rows counted 5,945 Running, 5,441 Runnable, 5,110 Blocked, 783 Interrupted, and 54 Preempted states. These are profiler sample counts, not elapsed-time percentages or CPU-share measurements. The reviewed exports contain no ready/frame-presented marker. This is diagnostic evidence only; it does not establish launch readiness, idle/active footprint, desktop/launcher MCP sharing, or open-session counts by pooling key.
