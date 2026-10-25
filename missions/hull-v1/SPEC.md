---
id: OPR.99.0.17
mission: hull-v1
stage: wip
created: 2026-10-21
intent: "Build Hull per GOAL.md: a net-new, fully Rust, lightweight desktop app for running teams of agents, at Zed and Zeron quality."
depends_on: []
---

# Mission: Hull v1

## Intent

Build Hull as described in [GOAL.md](../../GOAL.md). The running app is the only thing that counts.

## Done so far

Research, architecture and foundation are finished and live in code: harness, OpenAI and Claude sign-in with fallback and cost, MCP, SQLite store with replay and fencing, resume, idle shutdown. Slices 04 to 08 each have core, store and runtime work merged. What is missing is mostly the app: the screens in [docs/design/ia.md](../../docs/design/ia.md).

## Slices

| # | Slice | Next |
|---|---|---|
| 04 | ui-and-seat-view | Projects-first sidebar, task-title rows, seat view with transcript, terminal and takeover |
| 05 | doing-the-work | Inbox per ia.md, New work composer, Routines screen, end-to-end proof |
| 06 | user-model | Runtime facade, proposals in inbox, score holdout at 38, re-score at 50 |
| 07 | autonomy | Briefing projection, away switch and briefing screen, simulated away proof |
| 08 | voice | Capture, model install, push-to-talk in every input, measured corpus |
| 09 | headless-cli | Headless prompt mode, structured output and honest exit status |
| 10 | seat-harness-tools | Editing, search, prompt layers, loop protection, compaction and caching |
| 11 | ui-polish-pass | Consistent surfaces and a finished sidebar |
| 12 | harness-completeness | Persistent seat todos first, then the essential harness gaps |

Each slice's `PROGRESS.md` lists its next steps in order. Slices run in numeric order. Independent preparation does not change that order or stop work already in flight. UI work follows ia.md's build order. The remaining acceptance and documentation queue is in [PROGRESS.md](PROGRESS.md#after-slice-11).

## Rules

- ia.md is the UX authority. Every UI change names the user job it serves and the reference pattern it follows.
- Build, `fmt`, `clippy -D warnings`, tests, one review, merge to main. Nothing else.
- Make the call Tayo would make, log it in [DECISIONS.md](../../DECISIONS.md), keep going.

## Out of scope for v1

Plugin system and remote/mobile access. Keep clean extension points and a remotely deliverable inbox.

## Mission close

design.designer gives a passing native grade of the release app against Zed (general chrome) and Zeron (agent surfaces), light and dark, wide and rail, on every main surface.
