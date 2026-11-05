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

- [ ] OPEN: one pass on the final build. Screenshots of every screen and state reviewed against references, issues fixed.
- [x] Deterministic seat takeover and handback proven: a request during an active run settles after the run drains, explicit confirmation acquires control, handback succeeds, and held delivery replays once.
- [ ] OPEN: one release-app check that typing takes control. Production composer typing guard proven in a release-app flow.
- [x] KEEP (performance is GOAL 13, first-class): `crates/runtime/examples/footprint.rs` runs five samples each for the release `hull-app` with 1 and 10 durable SQLite seats. It reports launchd-submit-to-database-open startup, ten-second idle RSS, median/range, and per-added-seat RSS delta; raw observations go to the Jcode scratch directory and the method stays in `docs/qa/footprint-baseline.md`. The 2026-11-03 release measurements and raw artifact are recorded there. The Slice 13 1/5/20 evidence remains historical. The old split-path matrices, desktop script and feature-gated proof socket were removed after recording the real desktop-host measurements. No thresholds or sign-offs.

## Host delegation bridge acceptance

The temporary Hull-to-project-lead bridge is not accepted end to end. The current implementation delegates only after an explicit project is identified, records work with user attribution, and does not impersonate the lead. Runtime and Store tests are not proof of the remaining product behavior.

- [ ] OPEN: Clarification that requires user input is delivered through the Inbox/decision path; current behavior only settles host chat with clarification text.
- [ ] OPEN: A pending delegation wake survives restart and the lead's result returns to the originating host chat. Neither result delivery nor replacement/recovery behavior is established.
- [ ] OPEN: Project-target wording is accepted only when explicit and unambiguous, including missing or ambiguous project cases; no real-model proof has been run.
- [ ] OPEN: If final Store authorization loses a race after the content-addressed artifact is written, the unpinned artifact is cleaned up or its harmless retention is established.
- [ ] OPEN: Real-model and release-app proof on a PR head and CI-built shared `dev` SHA. Review of `f7694dc20b47abd9c245af0aa8a86dc20899d213` was read-only and found no source-level authorization bypass; it does not constitute full Hull-lead acceptance.
