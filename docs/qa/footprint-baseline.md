# GOAL 13 footprint evidence

**Status: an alpha footprint baseline is accepted from the 15-sample 1/5/20 production desktop-host matrix recorded in [Slice 13 progress](../../missions/hull-v1/slices/13-emergency-stabilise/PROGRESS.md). No absolute memory budget is set. Same-host cross-project isolation remains unproven, so full GOAL 13 acceptance remains open.** The split-path matrices below are historical and separate from the accepted baseline. See also the [Slice 04 native workload](../../missions/hull-v1/slices/04-ui-and-seat-view/PROGRESS.md).

## Required acceptance

Measure zero-seat reference plus 1/5/20 seats, idle and active, through one production host path, with real SQLite, deterministic provider, controlled local MCP, and at least five timestamped samples per cell. Report coordinator/child/tree RSS, processes, MCP sessions/connections by pooling key, and per-process/total file descriptors. Fix the workload and warmup, preserve raw data, and report median/range. Verify same-key reuse, project/root/auth isolation, cleanup and 1-to-20-to-1 growth/shrink. No remote or paid provider calls. Idle means durable dormancy and resource release, not a quiet live stream.

The runner is `scripts/f6-footprint-matrix`; its split-path invocation is `--measure --samples 5 --hull-bin PATH --idle-after-seconds 10`. Active cells use the Runtime facade; idle cells use the production CLI. This does not measure the desktop app or establish a unified host-path curve. Runtime diagnostics must not log prompts, tool payloads, commands, credentials, endpoints or auth headers.

## Slice 13 split-path rerun, 2026-10-31

Five samples in each of eight groups. Active cells used Runtime facade, fake provider and local stdio MCP; idle cells used production CLI dormancy. Candidate `3dfaca48c5061d67e5265924320cba801339dd80`, macOS 27.2 arm64, Rust 1.99.1, debug profile. Both binaries built and the matrix exited 0; before/after hashes matched. Host load is represented only by pre/post snapshots, not continuous monitoring.

Raw artifacts: `~/.jcode/scratch/hull-footprint-3dfaca48c506-20261031T031122Z/`. `observations.csv` SHA-256 `44a85019ecebac8d818269e00b8490409c148ebc14f3451d227960d33b88dd8d`; `provenance.txt` SHA-256 `b37b5b665b5f76f65acfd8ab1b49bcc45eabd43f92965c40cedc564218236784`. No user database or remote provider was used. RSS can double-count shared pages.

| Seats / state | Host | Startup median ms (range) | Tree RSS start KiB median (range) | Tree RSS end KiB median (range) | FD total |
|---|---|---:|---:|---:|---:|
| 0 / active reference | Runtime | 145.672 (140.019-176.476) | 55,680 (49,936-56,208) | 55,472 (50,256-56,144) | 117 |
| 1 / idle reference | CLI | 160.948 (134.668-925.204) | 56,480 (56,352-56,624) | 56,480 (56,352-56,640) | 115 |
| 1 / idle | CLI | 135.738 (133.343-162.823) | 56,528 (56,352-56,880) | 56,480 (48,032-56,896) | 115 |
| 1 / active | Runtime | 487.113 (474.055-493.148) | 57,408 (57,104-57,552) | 57,312 (57,008-57,456) | 117 |
| 5 / idle | CLI | 135.795 (135.693-162.390) | 56,480 (36,288-56,560) | 56,480 (36,304-56,560) | 115 |
| 5 / active | Runtime | 555.353 (534.270-572.413) | 58,176 (58,080-58,336) | 57,552 (41,120-57,808) | 117 |
| 20 / idle | CLI | 136.018 (134.558-187.015) | 56,592 (37,616-56,656) | 56,528 (37,472-56,672) | 115 |
| 20 / active | Runtime | 869.208 (849.436-890.720) | 60,064 (59,760-60,656) | 58,128 (39,696-58,368) | 117 |

Process count stayed at two. Six RSS drops were retained, not filtered, in the CSV: one 1-seat idle, two 5-seat active, one 20-seat idle and two 20-seat active observations. Within-path end-RSS medians rose 48 KiB (0.085%) from 1 to 20 idle CLI seats and 816 KiB (1.424%) from 1 to 20 active Runtime seats. FD totals stayed 115 idle and 117 active. These are measurements, not budget passes. The 20% figure is only a provisional review trigger.

This split-path run has no unified desktop-host curve, per-key MCP counts, or root/auth isolation. The 0-seat Runtime-active row is not an idle control. Current evidence and remaining gaps are summarized in Slice 13 progress; do not combine this dataset with later matrices.

## Distinct 43cb split-path run, 2026-10-31

This separate run recorded 40 observations across eight groups, with five samples per group. Active cells used the Runtime facade with a deterministic provider and local stdio MCP; idle cells used the production CLI. QA verified the raw artifacts and provenance, including active barriers and idle dormancy/reacquisition markers. These are separate host paths, not one coordinator curve, and do not exercise the desktop/launcher host or establish GOAL 13 acceptance.

Pinned source: `43cb356b76cc8fe9bdae4ea521b4b0a73053fd2a`, clean worktree. The build and matrix exited 0 on macOS 27.2 arm64 with Rust/Cargo 1.99.1, debug profile, and a 10-second idle timeout. Run-pinned SHA-256 values: `hull` `3a70dcc98978f25191efd96f57866cb3b9d628c1833276d97cf635f468bbe1c1`; runner `fa89dfd4f7a8d79adcca236511def2e70f58a734a9f8c5aa9b52326e07b37206`. A later shared-target check found newer binaries, so the matrix was not rerun and those later binaries are not identified as the measured artifacts.

Raw artifacts: `/Users/light/.jcode/scratch/hull-footprint-43cb356b76cc-20261031T065507Z/`. `observations.csv` SHA-256 `5a33d355afba0a9cebe2f5bd8c7c02f40c5b2a06b62edadbe73416192ca72509`; `provenance.txt` SHA-256 `c513496bd42bacfafc3432679087df1e67e5861c0c56761eb7ef9748b825fd35`.

| Seats / state | Host path | Startup ms median (range) | Tree RSS start KiB median (range) | Tree RSS end KiB median (range) | FD total start/end |
|---|---|---:|---:|---:|---:|
| 0 / active reference | Runtime | 143.337 (137.744-152.609) | 52,784 (49,840-52,832) | 52,720 (50,016-52,768) | 117 / 117 |
| 1 / idle reference | CLI | 139.724 (138.668-833.609) | 54,144 (54,112-54,592) | 54,144 (54,128-54,592) | 115 / 115 |
| 1 / idle | CLI | 138.244 (137.580-140.395) | 54,144 (54,128-54,576) | 54,176 (54,032-54,576) | 115 / 115 |
| 1 / active | Runtime | 477.913 (466.747-498.688) | 55,072 (54,768-55,200) | 54,976 (54,672-55,104) | 117 / 117 |
| 5 / idle | CLI | 140.063 (135.305-167.595) | 54,272 (54,096-55,200) | 54,272 (54,096-55,232) | 115 / 115 |
| 5 / active | Runtime | 531.880 (522.965-541.553) | 55,936 (55,648-56,336) | 55,456 (55,152-55,712) | 117 / 117 |
| 20 / idle | CLI | 138.878 (134.702-139.218) | 54,368 (54,272-54,496) | 54,368 (54,272-54,512) | 115 / 115 |
| 20 / active | Runtime | 845.383 (813.746-890.418) | 58,368 (57,232-58,480) | 56,560 (56,288-56,640) | 117 / 117 |

Process count stayed at two. RSS can double-count shared pages. The 833.609 ms idle-reference startup remains in the sample range. End-RSS changes are observed deltas, not budget passes. This run records MCP lifecycle activity, not open sessions by pooling key, pool reuse, or project/root/auth isolation. No absolute memory budget is approved; the proposed 20% value remains an investigation trigger only.
