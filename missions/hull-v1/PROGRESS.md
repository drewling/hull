# Progress: Hull v1

State 2026-10-25: slices 04 to 11 retain their existing implementation and acceptance work. Slice 12 is planned, not built. Per-slice state, evidence and next steps live in each slice's `PROGRESS.md`.

- [x] Research, architecture, foundation (closed slices 01 to 03, in git history)
- [ ] Slices 04 to 12 accepted against their proof contracts
- [ ] Final native grade against Zed and Zeron

## After slice 11

This is the remaining queue, not a reason to stop in-flight work or undo earlier fixes. Implementation stays in numeric slice order. Finishing a later slice does not mark earlier acceptance complete.

1. **12: Harness completeness.** Persistent per-seat todos first, then the essential gaps in [its SPEC](slices/12-harness-completeness/SPEC.md).
2. **Slice 04 acceptance.** Close the remaining recorded-run and running-app proof gaps in [its PROGRESS](slices/04-ui-and-seat-view/PROGRESS.md). Preserve earlier sidebar fixes and their evidence.
3. **Open nits.** Work the remaining [NOTES.md list](NOTES.md#open-nits), deleting items already fixed by polish rather than rebuilding them.
4. **Build hull-v2.** Reconcile hull-v2 specs against current main and the one-switch autonomy, then build in order: 01 skills-and-commands, 02 hooks, 03 web-search. The preserved `design-architect/slice10-contract` branch is planning input, not work to replay. Use the same SOP and whole-capability PR sizes.
5. **User-facing docs and screenshots.** Refresh them after polish lands, using the current running app rather than older captures.

## Docs needing a V2 pass

List only. These are not rewrites in this PR.

- `GOAL-V2.md`: hooks, skills, slash commands, web search and remaining harness extensions.
- `PRODUCT.md`: the shipped team workflow and the boundary between v1 and V2.
- `docs/design/ia.md`: remaining composer modes, team oversight and any new V2 surfaces.
- `docs/architecture/domain.md` and `docs/architecture/foundation-interfaces.md`: persisted harness state and future extension seams.
- `docs/architecture/autonomy.md`: apply the one-switch contract to future tools without restoring removed gates.
- `docs/qa/test-plan.md`: real-app coverage for the final harness and V2 user flows.
- `README.md` and user-facing usage docs: onboarding, commands and current screenshots after polish.
