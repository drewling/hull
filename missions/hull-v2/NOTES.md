# Notes: Hull v2

## Restart path

Read [GOAL-V2.md](../../GOAL-V2.md), then the mission [PROGRESS](PROGRESS.md) and [SPEC](SPEC.md), then the active slice's SPEC and PROGRESS. The mission progress is authoritative for priority and authorization.

## Active priorities

Follow [mission PROGRESS](PROGRESS.md) in its listed order: 01 Skills and commands, 02 Hooks, 03 Web search, 03b Model change at turn end, 04 Agent-run team, 05 The operator, 06 Remove work-blocking limits, 07 Repository and team friction, then the documentation pass. Slice 06 has partial implementation, but its broader batch acceptance remains open.

## Open nits

No separate mission-level nits are recorded. Keep product gaps in the owning slice's SPEC proof contract or PROGRESS acceptance gaps.

- Hull-lead (Slice 04): the host-chat bridge does not return the lead's result to the chat, and "ask the lead of X to ..." wording is not accepted; only "Please delegate ... to <project>". The one real-model proof is unrun until a CI dev build contains it. Owner: core-impl-3, product.
- Away briefing (Slice 05): the Why line and Once label are unproven in the app because no store has an autonomous decision. Needs a real one, none made up. Owner: core-impl-2, product.
- Hooks (Slice 02): Stop while a hook is mid-output and human-control fences were never run in the app. Owner: core-qa, product.

## Quality pass (remaining work, from the removed QUALITY-PASS.md)

- Live projections: extend where needed without losing independent freshness, error handling or safe cursor acknowledgement.
- Named actions, shared loading/empty/error states and theme tokens on every screen.
- Actionable errors and redacted diagnostics, no reachable production panics, no blocking async work. Do not claim detached operations are cancellable.
- Verify provider authentication, streaming, tools, usage and cancellation across adapters.
- Simplify hot paths and large production modules while preserving behavior. Measure, do not infer wins from file size.
- Review lint suppressions, reconcile docs with the running app, finish native UI acceptance. The final code-aligned docs sweep goes last.
- Footprint: desktop workload, MCP accounting, credential and project isolation, seat reuse and cleanup. Partial measurements do not establish GOAL footprint acceptance.
