# Progress: Autonomy

State 2026-10-23: in progress. Design: [docs/architecture/autonomy.md](../../../../docs/architecture/autonomy.md).

## Built

- Store: revisioned presence, away policy, bounded event-derived briefing with stable interval high-water pagination, and away-period acceptance journeys. Interval close and factual projection from the event log are implemented.
- Runtime: presence and briefing facade. Away-policy admission enforcement for never-list effects is not implemented yet.

## Acceptance gaps

- Automatic answers and the Runtime never-list/effect broker gate are not implemented. The detailed A2 contract is in [autonomy.md](../../../../docs/architecture/autonomy.md); see [RESEARCH.md](RESEARCH.md) for the implementation gap and reuse guidance.
- The away switch and briefing screen have not been built or received the required designer pass.

## Next, in order

1. App: away switch in the sidebar footer, away briefing screen per ia.md.
2. Simulated away period proof: decisions made per the user model, never-list actions held, briefing matches the log.
