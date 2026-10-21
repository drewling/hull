# Progress: Architecture and domain model

> Current state and retained outcomes for this slice. In-process steps belong
> in the working agent's todo tool. For current acceptance under the selected
> proof policy, run `rig proof show <slice>`; this log is not a second checklist.
> See the `mission-slice-sop` skill and the conventions SSOT
> (`docs/reference/sdlc-conventions.md` in the OpenRig source repository,
> `$OPENRIG_HOME/reference/sdlc-conventions.md` when installed).

## Current state

Architecture and six ADRs merged to main via PR #6 (c973d4a) on 2026-10-21 after independent review (verdict: Merge OK). Remaining for this slice: Cargo workspace with six empty crates (core.impl-2, branch slice-02/workspace) and macOS CI plus test plan (core.qa, branch slice-02/ci). ADRs are still marked draft and move to accepted once workspace and CI merge. Scheduling after Quit or during sleep is an approved gap in ADR 0002 and DECISIONS.md.

## Outcomes

- Merged contracts (PR #6): [architecture](../../../../docs/architecture/README.md), [validation map](../../../../docs/architecture/validation.md), [ADRs](../../../../docs/adr/0001-runtime-and-domain-boundaries.md). Author checks and PR proof will be attached through `rig proof add` after the documentation commit. No Cargo or native-app proof exists for this draft.
