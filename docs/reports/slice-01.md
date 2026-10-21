# Slice 01 report: research and spec

Date: 2026-10-21. Author: main.lead. Status: closed.

## Outcome

Fourteen cited research docs and a one-page `SUMMARY.md` are on `main` under `docs/research/`. They cover every GOAL.md area plus the toolkit decision input and a source map with licences. Slice 02 designed from them.

## What was verified

- Every doc was read cold by review.reviewer, who spot-checked links, pinned paths, versions and licences against primary sources. Real defects were found and fixed before merge: a wrong Zeron hash, dead links to local-only commits, a mislabelled Mobbin screen, a stale SQLite licence note, and a mixed local/remote pin baseline.
- Mobbin screens are cited with real IDs in the UI docs and the persistence doc. The reviewer confirmed the URLs resolve to the right apps. The screen content itself rests on the author's inspection.
- Merged PRs: #1 toolkit, #2 UX, #3 providers/MCP/routines/away/persistence/voice, #4 sources, #5 harness/work/user model, #7 and #9 citation fixes, #11 Mobbin persistence.

## What was not verified

- Nothing runtime, performance or compatibility. No benchmark was run. The GPUI spike (ui.impl) and the voice benchmarks are the first real measurements.
- Whether the `gpui_platform` crate is published.
- No formal GitHub approvals exist because all seats share one account. The reviewer's written verdict is the approval of record (`DECISIONS.md`).

## Decisions made (`DECISIONS.md`)

Omnigel, Crews and Instant-SME are concept-only. jcode and OpenRig pin to the remote fork heads. Native speech engines are allowed behind a trait. The review gate runs on reviewer verdicts. Seat startup files are not committed.

## Follow-ups

- Run the GPUI spike before slice 04 commits to a toolkit version.
- Benchmark voice engines in slice 08.
- `rig proof show` resolved to another repo's workspace for a seat. This looks like an OpenRig tooling issue and needs the advisor's attention. Author-check proof files were written to the shared root by `rig proof add` and committed by the lead.
