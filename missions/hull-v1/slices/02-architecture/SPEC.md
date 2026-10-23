---
id: OPR.99.0.17.2
slice: 02-architecture
mission: hull-v1
status: done
stage: wip
verified: 2026-10-23 against main (docs/architecture and docs/adr)
created: 2026-10-21
intent: "Crate layout and core domain model (projects, optional missions and slices, seats, pods, queue, decisions, routines, user model), persistence and event model, clean extension points for plugins and remote delivery. ADRs in docs/adr."
depends_on: ["OPR.99.0.17.1"]
---

# Slice 02: Architecture and domain model

## Intent

One consistent architecture for all six phases, designed from slice 01's findings.

## Mini-requirements

1. Cargo workspace and crate layout (e.g. core domain, store, harness, providers, mcp, scheduler, usermodel, app/ui, voice later) with clear dependency direction. Rationale in `docs/adr/`.
2. Core domain model: project, mission (optional), slice (optional), seat, pod, task (ad-hoc or slice-bound), queue item, decision, routine, transcript, user model. Ad-hoc work must not need a mission.
3. Persistence and resume design: file-first state (OpenRig's resume-from-files approach), crash and sleep safety, idle shutdown and wake.
4. Event model so UI, inbox and future remote delivery all read the same stream.
5. Extension points for plugins and remote, documented, not built.
6. Workspace compiles with empty crates, CI runs fmt, clippy -D warnings and tests on macOS. Merged to main by PR.

## Proof contract

- [x] ADRs merged, workspace builds, CI green on the PR.
- [x] Reviewer approves the domain model against GOAL.md requirements 1 to 12.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
