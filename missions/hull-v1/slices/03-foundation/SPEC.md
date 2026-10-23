---
id: OPR.99.0.17.3
slice: 03-foundation
mission: hull-v1
status: placeholder
stage: wip
verified: 2026-10-21 against scaffold (rig scope create)
created: 2026-10-21
intent: "Rust harness, providers with per-seat model choice, automatic fallback and cost per mission and seat, latest MCP, core domain model, file-based persistence, resume after restart, crash or sleep, configurable idle shutdown and wake. Works headless end to end with tests."
depends_on: ["OPR.99.0.17.2"]
---

# Slice 03: Phase 1: Foundation

## Intent

Phase 1: Foundation from GOAL.md, working end to end and verified before the next phase starts. Research first (Mobbin and current open-source examples), cite sources in the slice.

## Mini-requirements

1. Harness: agent loop, tool calls, streaming, cancellation, rebuilt in Hull's architecture (port from jcode with attribution where it fits).
2. Providers covering roughly jcode's set, model per seat or task type, automatic fallback when rate-limited or down, cost tracked per seat and mission.
3. Latest MCP spec support (stdio and streamable HTTP), verified against a real MCP server.
4. Core domain model and file-based persistence. Kill -9 mid-task and restart: the seat resumes where it was.
5. Configurable idle shutdown of seats and rigs, and wake with state intact.
6. Reopened: the foundation UI (window, titlebar, shell chrome) matches Zed and Zeron quality in a native side-by-side capture of the signed release build, judged by design.designer. Slice 03 is not ready until that Pass is recorded.

## Proof contract

- [x] Headless end-to-end test: create project, seat, run a task with a tool call through a real provider, force a provider failure and see fallback, see cost recorded.
- [x] Crash/restart and idle shutdown/wake tests pass. CI green.
- [x] Independent review approved, PRs merged to main, DECISIONS.md updated.

---

> **How you work this slice (SOP):** conventions SSOT: `docs/reference/sdlc-conventions.md` (installed: `$OPENRIG_HOME/reference/sdlc-conventions.md`) — read its COMPONENT MENU first: your mission chooses the build path (the simple default flow · the wave model · the assigned rigorous overlay) and the planning rigor (the P0–P4 dial); do not assume the heavy flow unless your mission or dispatch assigns it. Full flow for the default path: the `mission-slice-sop` skill. The floor on every path: track on PROGRESS.md; evidence lands via `rig proof add` (never hand-placed); a slice is **not done** until its promised outcomes have evidence; verify with `rig scope audit`.
