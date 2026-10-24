# Progress: Autonomy

State 2026-10-23: in progress. Design: [docs/architecture/autonomy.md](../../../../docs/architecture/autonomy.md).

## Built

- Store: revisioned presence, away policy, bounded event-derived briefing with stable interval high-water pagination, and away-period acceptance journeys. Interval close and factual projection from the event log are implemented.
- Runtime: presence and briefing facade. Away-policy admission enforcement for never-list effects is not implemented yet.

## Acceptance gaps

- Automatic answers and the Runtime never-list/effect broker gate are not implemented. The detailed A2 contract is in [autonomy.md](../../../../docs/architecture/autonomy.md); see [RESEARCH.md](RESEARCH.md) for the implementation gap and reuse guidance.
- The away switch and briefing screen have not been built or received the required designer pass.
- Cross-slice Slice 04 release proof:
  - Proven: real Luna low OAuth run through `hull -p`; auth-type route-selection test passed.
  - Not proven: app streaming, takeover, typing guard, handback, and held replay. The release app cannot load the CLI-created project because its workspace root is null.

## Next, in order

1. Store: add the validated automatic-answer transaction, including durable authority/evaluation/policy provenance and atomic event/continuation recording. Freeze the required slice 06 evaluation and W3b continuation-hold contracts first, as specified in [autonomy.md](../../../../docs/architecture/autonomy.md).
2. Runtime: implement away-answer proposal/admission and trusted, fail-closed effect classification/never-list enforcement at the tool broker, bound to current policy and action revisions.
3. App: away switch in the sidebar footer and away briefing screen per ia.md.
4. Simulated away period proof: decisions made per the user model, never-list actions held, briefing matches the log.
