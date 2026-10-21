# Progress: Architecture and domain model

> Current state and retained outcomes for this slice. In-process steps belong
> in the working agent's todo tool. For current acceptance under the selected
> proof policy, run `rig proof show <slice>`; this log is not a second checklist.
> See the `mission-slice-sop` skill and the conventions SSOT
> (`docs/reference/sdlc-conventions.md` in the OpenRig source repository,
> `$OPENRIG_HOME/reference/sdlc-conventions.md` when installed).

## Current state

Architecture draft prepared on `slice-02/architecture`: six proposed boundaries, domain/authority, durability/events, six ADRs and a GOAL 1 to 12 validation map. Lead approved the six-boundary skeleton and awake-only lifecycle on 2026-10-21. No foundation implementation or full slice acceptance is claimed.

Final research PRs #1 to #5 are merged and reconciled. Ready architecture PR #6 is under lead routing for independent domain/ADR review. Empty Cargo workspace is assigned to core.impl after ADR merge, macOS CI to core.qa. Scheduling after Quit or during sleep remains an explicitly approved gap in ADR 0002 and root DECISIONS.md. Runtime/native checks are future phase evidence, not documentation proof.

## Outcomes

- Draft contracts: [architecture](../../../../docs/architecture/README.md), [validation map](../../../../docs/architecture/validation.md), [ADRs](../../../../docs/adr/0001-runtime-and-domain-boundaries.md). Author checks and PR proof will be attached through `rig proof add` after the documentation commit. No Cargo or native-app proof exists for this draft.
