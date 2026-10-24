# Progress: Autonomy

State 2026-10-23: in progress. Design: [docs/architecture/autonomy.md](../../../../docs/architecture/autonomy.md).

## Built

- Store: revisioned presence, away policy and bounded briefing, with away-period acceptance journeys.
- Runtime: presence and briefing facade, away admission that fails closed for never-list effects.

## Acceptance gaps

- Simulated away-period proof has not yet verified decisions against the user model, never-list holds, and briefing accuracy against the event log.
- The away switch and briefing screen have not been built or received the required designer pass.

## Next, in order

1. Interval close and a factual briefing projection from the event log.
2. App: away switch in the sidebar footer, away briefing screen per ia.md.
3. Simulated away period proof: decisions made per the user model, never-list actions held, briefing matches the log.
