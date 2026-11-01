# GOAL 13 footprint evidence

**Status: no accepted GOAL 13 baseline or absolute memory budget.** Current evidence is a scoped split-path matrix, not acceptance. See [Slice 13 progress](../../missions/hull-v1/slices/13-emergency-stabilise/PROGRESS.md) and the [Slice 04 native workload](../../missions/hull-v1/slices/04-ui-and-seat-view/PROGRESS.md).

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

Remaining gaps: one host path for idle and active, desktop/app measurements, per-key MCP session counts, root/auth isolation, and a same-run growth/shrink/cleanup cycle. The 0-seat Runtime active reference is not an idle CLI control. Next useful step is a one-seat desktop-host smoke covering idle and active states plus MCP pooling-key counts, then expand on that same path. Do not combine this run with earlier matrices.
