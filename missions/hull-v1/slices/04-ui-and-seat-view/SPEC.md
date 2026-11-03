---
id: OPR.99.0.17.4
slice: 04-ui-and-seat-view
mission: hull-v1
status: active
stage: wip
created: 2026-10-21
intent: "App shell to the Zed and Zeron standard, keyboard-first with a command palette, and a seat view of every seat in a project: live activity, one chat per seat, take over by typing and hand back with a typing guard. Screenshot-reviewed against references."
depends_on: []
---

# Slice 04: Phase 2: UI and seat view

## Intent

Phase 2: UI and seat view from GOAL.md, working end to end and verified before the next phase starts.

## Mini-requirements

1. App shell to the Zed/Zeron standard, keyboard-first, command palette from day one. Mobbin and Zed/Zeron references cited.
2. Seat view: every seat in a project, live status, open its chat, take over by typing in it and hand back.
3. Typing guard: automatic messages never land in a seat the user is operating.
4. Fast: launch to usable shell under 500 ms median, no dropped frames while scrolling, measured on the release build.
5. Quality bar: every screen and flow this slice touches matches Zed and Zeron quality, checked by running the signed release build next to them, judged by design.designer. Gaps the designer finds for a screen this slice owns become plan items in this slice. The slice is not accepted without that designer Pass.

## Proof contract

- [ ] KEEP: one pass on the final build. Screenshots of every screen and state reviewed against references, issues fixed.
- [x] Deterministic seat takeover and handback proven: a request during an active run settles after the run drains, explicit confirmation acquires control, handback succeeds, and held delivery replays once.
- [ ] SIMPLIFY: one release-app check that typing takes control. Production composer typing guard proven in a release-app flow.
- [ ] KEEP (performance is GOAL 13, first-class): one footprint command prints startup time, idle memory at 1 seat and at 10 seats, and memory per added seat (5 samples, median) on the release build. Results go in docs/qa/footprint-baseline.md. Slice 14 item 8 trims f6 into this one command or writes a smaller new one, whichever ends smaller. The 1/5/20 matrix, active cells, desktop matrix script and footprint_proof go. Before number: about 168 MB idle (Slice 13 item 5). UI responsiveness on a long chat is checked by hand on the release build (scroll and type in a long transcript, note any stall). CUT only the ritual: thresholds, sign-offs and budget boxes. Deletion PRs report before and after where easy.
- [ ] CUT: duplicate of the PR check rule. CI green for the acceptance changes.
- [ ] CUT: review and merge follow the PR policy in AGENTS.md. Independent review approved, PRs merged to main, DECISIONS.md updated.
