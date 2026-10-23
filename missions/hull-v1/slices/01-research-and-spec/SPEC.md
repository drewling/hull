---
id: OPR.99.0.17.1
slice: 01-research-and-spec
mission: hull-v1
status: done
stage: wip
verified: 2026-10-23 against main (research merged in PRs #1 to #5)
created: 2026-10-21
intent: "Capture what to take from Zeron, Zed, OpenRig, Crews, Instant-SME, Omnigel and jcode plus the best current open-source examples (web and Mobbin) into a short spec per feature area, with licence notes. No product code."
depends_on: []
---

# Slice 01: Research and spec

## Intent

Know exactly what to take from each source and from the best current open-source work before any design. Output is a short, cited spec per feature area. No product code.

## Mini-requirements

1. `docs/research/sources.md`: for Zeron, Zed (and GPUI), OpenRig, Crews, Instant-SME, Omnigel (`/Users/light/Downloads/omnigel-sharing-bundle-0.1.0`), jcode (`/Users/light/Documents/GitHub/jcode`) and the owner's forks: what to take, what to leave, licence, and the exact files or modules worth porting.
2. One file per GOAL.md requirement area in `docs/research/` (harness, providers and fallback, MCP, UI shell and command palette, seat view and takeover, missions and ad-hoc work, decision inbox, routines and scheduling, user model, away mode and briefing, persistence and idle shutdown, voice). Each lists the 2 to 4 best current open-source examples found by web research (with links and dates), the Mobbin patterns for any UI (screens referenced), and a recommendation.
3. A toolkit decision input: GPUI vs other Rust UI options, with evidence (performance, maturity, licence, macOS quality).
4. `docs/research/SUMMARY.md` under two pages that slice 02 can design from.

## Proof contract

- [x] All files in 1 to 4 exist, every recommendation cites at least two sources, and licences are recorded.
- [x] Independent reviewer confirms nothing important from GOAL.md is missing.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
