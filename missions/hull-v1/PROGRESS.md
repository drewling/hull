# Progress: Hull v1

Current state (2026-11-01): Slice 13, Emergency stabilise, is active under the owner directive and tracks only items 4 and 5. Items 1 and 3 are closed from active Slice 13 tracking. Former item 2 is not done and remains ordinary Slice 04 to 11 work in the normal queue and each slice's `PROGRESS.md`. This includes every undelivered promise in each full SPEC and every unticked proof-contract box, even if not listed under Acceptance gaps. A slice is done only when its full SPEC is delivered. See the [Slice 13 SPEC](slices/13-emergency-stabilise/SPEC.md) and [PROGRESS](slices/13-emergency-stabilise/PROGRESS.md).

Slices 04 to 12 retain implementation or acceptance work. Slice 12 has substantial implementation with open proof gaps. See each slice's `PROGRESS.md` for current status.

Through main `565e932f`, transcript messages and fenced code have copy actions and keyboard-reachable code scrolling (#1138). Native visual, keyboard and VoiceOver evidence remains in [Open nits](NOTES.md#open-nits) (#1143). User-model import selections above five files have read-only paged previews, not cross-page adoption (#1139); journal reads reject future high-water boundaries (#1141). See [user-model progress](slices/06-user-model/PROGRESS.md) for its remaining proof gaps. The Slice 13 host sample was idle with no cohort or active work, and is not matrix or budget acceptance (#1124). Recent Runtime and Store increments are summarized in [V2 progress](../hull-v2/PROGRESS.md), not as V1 acceptance.

- [x] Research, architecture, foundation (closed slices 01 to 03, in git history)
- [ ] KEEP: the real milestone, judged on the running app. Slices 04 to 12 accepted against their proof contracts
- [ ] KEEP: Tayo grades the app. Final native grade against Zed and Zeron

## After slice 11

This is the remaining queue, not a reason to stop in-flight work or undo earlier fixes. Implementation stays in numeric slice order. Finishing a later slice does not mark earlier acceptance complete.

### Screen fixes (interleaved)

These run alongside the numbered queue below as normal slices. They do not displace slice 12 or in-flight work. Worst screen first. Each item is one PR a person can see working, built to [its spec](../../docs/design/screens/) and the [shared patterns](../../docs/design/patterns.md), with light, dark and 900 wide captures.

1. **Seat view as one chat (ui-impl).** Delete the Transcript and Terminal tabs and the Terminal view. The seat view is the chat with a composer at the bottom (reuse `ComposerPill` with the seat fixed). Typing in the composer takes control, with the typing guard on from the first keystroke. Add the screen header with the status chip (the shared `status_chip` from project home), Hand back as the primary action while you have control, the `...` overflow, and delete the footer control bar. [Spec](../../docs/design/screens/seat-view.md).
2. **Seat view plan strip (ui-impl).** Collapsed by default to one row, plan items with state icons and no state words, and Refresh as an icon button shown only after a failed load.
3. **Seat view chat column (ui-impl).** Message blocks (your turn in a card, the reply as plain text, commands and their output as compact tool rows that expand), a centred column, no rules between turns, one rule under the header.
4. **Sidebar tree and seat rows (ui-impl).** The project tree per the [sidebar spec](../../docs/design/screens/sidebar.md): project, Needs you, Missions with slices, Pods with seats, chevrons, a 16 px indent per level, counts rolled up at every level, and tree keyboard (Up, Down, Left, Right, Enter, Home, End). One pod or none lists seats flat, and that is every project until pod names are projected, so hide those levels rather than faking them. The Store/Runtime mission and slice projection is implemented on `core-impl/sidebar-tree-projections` at commit `8b67528`; it exposes the project cursor and exact user-routed open-decision counts, with mission counts rolling up slices. Store-reopen coverage and full Store/Runtime tests passed after the latest main merge using an isolated Cargo target. PR #598 is open and awaiting merge; do not expose Missions in the tree until it merges. The tree is display only, because agents manage the team: no create, rename or move controls for pods, seats, missions or slices. The one manual control is "Change model" in the seat row's `...` menu (provider and model). Every seat row is the same height, task title first and role muted on the same line. Opening a seat from the palette opens it rather than only focusing its sidebar row. The Hull switcher menu gets Settings and Providers, which the copy already points to.
5. **Project home (ui-impl-2).** Screen header pattern with New work as the primary action. One age format everywhere ("Waiting 3h", not a mix with "Active 2h" and "3 hr"). Seat strip chips use the status chip. Follow-ups from #581: space the meta line so "1 working · 3 idle" doesn't run a separator into a dot (`spacing::XS`, or drop the dots), show the status chip tooltip in a capture, and turn the Seats list into the wrapping chip strip led by the task title, per [ia.md](../../docs/design/ia.md) Project home layout.
6. **Inbox (ui-impl-2).** Screen header pattern. Focus lands on the first Needs-you row when the main pane takes focus. The light focus outline reaches 3:1 contrast.
7. **Routines and New work (ui-impl-2).** Button tiers (one primary per screen), "Show all" aligned to the row inset, and the routine editor's hover and radius from `theme.rs`.

### Numbered queue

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
