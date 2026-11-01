---
title: UI performance budgets
created_at: 2026-10-21
kind: adr
---

# ADR 0007: UI performance budgets

Accepted 2026-10-21, with numeric targets frozen 2026-10-22. These are engineering targets, not measured results or limits on agent work. See [Slice 04](../../missions/hull-v1/slices/04-ui-and-seat-view/PROGRESS.md) for current acceptance.

| Metric | Target |
|---|---|
| Process-cold launch to usable shell | median 500 ms, p95 1,000 ms |
| Main-thread work per demanded frame | p95 5 ms, p99 8.3 ms |
| Presented scroll frames at 60 Hz | at most 1% missed deadlines, no interaction stall over 100 ms |
| Scroll input to visible update | p95 50 ms, p99 100 ms |
| Local command and selection feedback | p95 100 ms, p99 200 ms |
| Incremental UI RSS over matched Runtime | median 64 MiB at one idle seat, 128 MiB at 20 active seats; peak 256 MiB under 100-seat render stress |

Measure the actual release app on a recorded reference host. Use a real Runtime and variable-height streaming transcript; distinguish UI-thread timing from presentation and runtime-only memory from UI-attached memory. Preserve durable history when bounding UI caches. Report raw observations, workload, host conditions, uncertainty and unavailable metrics. A synthetic fixture, executable size, Render call or average frame rate alone does not prove startup, presentation, latency or RSS. Do not report a missing measurement as a pass.

Use the [footprint baseline](../qa/footprint-baseline.md) for 1/5/20 seat and MCP isolation and reuse measurements. Test cleanup after growth and shrinkage. Native accessibility and real provider/control paths remain separate from a rendering fixture. A threshold miss calls for investigation, not relabeling or silently changing the target. Historical workload and calibration detail remain in git history.
