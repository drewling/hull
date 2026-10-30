# Slice 13: Hull hands work to project leads

## Current state

The host conversation shipped in #875 as plain-text chat without project tools. The project delegation and default-lead seams exist, but Hull cannot yet route through them. No proof below is complete.

## Next, in order

1. **Hull to project lead. Owner: core-impl-3.** Extend the host conversation through a trusted project-resolution boundary and the existing `project.delegate_work` path. Handle ambiguous selection and safe replay, and persist the relationship needed to follow the work. Coordinate with ui-impl on the app-facing contract. Start after the in-flight PRs #884, #871, #853 and #843 land.
2. **Show the handoff. Owner: ui-impl.** Show the destination and lead's feed link in Hull, then real progress, result and failure. Remove the temporary composer notice only when routing works. Include accessible keyboard and empty/error states.
3. **Prove the flow.** Exercise the real app with a tiny Haiku 5.5 low-effort prompt, ambiguity, failures, restart and replay. Designer checks mouse and keyboard. Record exact results in the implementation PR.

## Acceptance gaps

- [ ] Hull cannot yet delegate project work to the default project lead from its conversation.
- [ ] Hull does not yet link the handoff to the seat feed or report its progress and result.
- [ ] The real-app, cheap-model, ambiguity and restart proof in SPEC is outstanding.
