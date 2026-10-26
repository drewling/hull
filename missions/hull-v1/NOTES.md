# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- Slices 01 to 03 are done. Work runs in numeric order: 04, 05, 06, 07, 08, 09 (headless CLI), 10 (seat harness tools), 11 (UI polish pass), 12 (harness completeness). If a step is blocked, take the next independent step instead of waiting. The remaining acceptance and documentation queue is in [PROGRESS.md](PROGRESS.md#after-slice-11).
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg`, same file as `Hull-Icon/Assets/icon.svg`). The app UI has no H mark today, only the About screen shows a small raster. Tayo wants the H in the UI: render `icon.svg` directly (vector, sharp at any size, theme-tinted for light and dark) as the brand mark at the top of the sidebar, then in empty states, the splash and the sign-in callback page (slice 09 item 8). Add it in the PR that next touches the sidebar (ui-impl), small and in Zed/Zeron taste, not a separate task. Do not recolor or redraw it, and show a screenshot in the PR.

## Open nits

Parked review and design follow-ups. One line each: item, PR it came from, owner, UI or not. UI items go to slice 11. Non-UI items fold into the next PR that touches the file. Delete the line in the PR that fixes it. The reviewer keeps this list current.

- Shortcuts: while recording Command palette, Backspace saves `backspace` instead of clearing the binding (observed light/dark at `1d19e14f`). #672, ui-impl-2, UI.
- Shortcuts: entering an occupied chord ends recording with an error and no Swap/Cancel choice; keep conflict resolution inline in the recording row (observed at `1d19e14f`). #672, ui-impl-2, UI.
- Shortcuts: clicking outside the recording field leaves it active and the next chord still binds (offscreen fixture observation at `1d19e14f`, native mouse path untested). #672, ui-impl-2, UI.
- Shortcuts: the Escape-to-cancel hint follows the entire list and is outside the viewport while recording at 1280x800 and 900x700; put the instruction in the recording row (observed at `1d19e14f`). #672, ui-impl-2, UI.

- README `learned.png` shows capture-seed text ("intentionally long capture example", "In review situation N"). The seed text is fixed in #478, so retake the image. #476, design-designer, not UI.
- README `composer.png` shows a "Model unavailable" chip. Consider a signed-in capture. #476, design-designer, not UI.
- README lists routine catch-up as "not there yet" while the code is on main. Re-check when slice 05 PROGRESS is refreshed. #476, design-designer, not UI.
- Seat control drain watch: a failing snapshot load retries forever with no user feedback, and the 100ms full `load_project` poll should back off. #513, ui-impl, not UI (logic).
- Seat view: give the Work plan header and Refresh a visible Tab path; the old tab buttons were removed by #599. #514, ui-impl, UI.
- Seat control from the palette: Cmd-Shift-T on project home gives no feedback because palette_notice renders only inside the palette. Verify that Taking control settles to control or an error, and prove successful Hand back. The old control-bar jargon was removed by #599. #506, ui-impl, UI.
- Project shell passes the host HOME through to commands. Decide whether a seat shell should get a project-scoped HOME, and verify the intended HOME when a CLI child overrides it. #521/#569, core-impl-3, not UI.
- The seat skill tool is registered only when HOME is set, so a missing HOME silently removes skills. Return an honest unavailable reason instead. #518, core-impl, not UI.
- Unattended turn cap: no app screen or CLI command sets it yet (docs say so), and a landing call that still returns tool calls is ignored without a note to the seat. #525, core-impl-3, not UI.
- Before-image capture reads an existing file whole before any size cap. Treat an over-cap file as snapshot unavailable when `project_edit` is wired to it. #534, core-impl-3, not UI.

- #566's two captures labelled Inbox actually show project home; relabel them or attach real Inbox captures (comment 6404736830). #566, ui-impl, not UI (PR evidence).
- Inbox rows reserve suggestion height even when no badge is rendered; size from visible lines (comment 6404736830). #566, ui-impl, UI.
- CLI authentication errors should distinguish missing saved sign-in from expired credentials (Slice 09 Open nits). #569, core-impl-3, not UI.
- Clarify small-cap Anthropic truncation and thinking-budget diagnostics (Slice 09 Open nits). #569, core-impl-3, not UI.
- Determine whether the Luna proof needed token refresh or persisted it elsewhere; unchanged metadata is not refresh proof, and no new live auth run is authorized by this nit. #569, core-qa, not UI.
- Project-home focused question rows need a keyboard path to Answer/Snooze, with actions visible on focus as well as hover (comment 6407746061). #580, ui-impl, UI.
- Separate the project-home working/idle separator from the next status dot (comment 6406982407; also in PROGRESS item 5). #581, ui-impl-2, UI.
- Capture or manually verify the project-home status-chip tooltip (comment 6406982407). #581, ui-impl-2, UI.
- Replace the project-home role-first Seats list with the task-title-led wrapping chip strip (comment 6406982407; PROGRESS item 5). #581, ui-impl-2, UI.
- Inbox Tab/Shift-Tab must reach the answer editor and options from a focused question row (comment 6407780079). #589, ui-impl-2, UI.
- Move Inbox Refresh into the screen header's right slot as a ghost icon button with a tooltip (comment 6407780079). #589, ui-impl-2, UI.
- Match the Routines Run now pill and adjacent overflow button heights at 900 wide (comment 6408005105). #596, ui-impl-2, UI.
- Finish remaining raw Routines sizes, including editor widths; the page-frame 64/24/32 token fixes are already closed by #623. #596, ui-impl, UI.
- Give learned-screen Show all a padded CONTROL_HEIGHT_SM focus target (comment 6409080640). #596, ui-impl-2, UI.
- Add Show fewer after expanding learned-screen evidence beyond three choices (comment 6409080640). #596, ui-impl-2, UI.
- Tighten the learned-screen gap above the new-choice summary to the section-gap token (comment 6409080640). #596, ui-impl-2, UI.
- Resume catalog integration after the quality pass: uncapped Anthropic still defaults to 4096; document unknown-model fallback/logging, OpenAI no-cap coverage and the separately authorized Haiku proof. #597, core-qa, not UI.
- Seat header metadata still omits the role (comment 6409682153). #599, ui-impl, UI.
- Remove duplicate first-load transcript messages: Loading transcript plus Loading transcript entries (comment 6409682153). #599, ui-impl, UI.
- Closed by #657: the malformed-keymap state shows one Open keymap file action, in the error banner (offscreen before/after capture in #657). #621, design-designer, UI.
- Visually verify routine-editor and delete-dialog token changes; #622 checked them by diff only because its capture click did not open the editor. #622, design-designer, UI.
- Startup-only host_config/project_mcp_config filesystem work still runs inside async APIs; audit direct callers separately from the app's dedicated startup thread. #633, core-impl-3, not UI.
- Adopt shared list stepping in Shortcuts, without treating local text editing as a command binding. #635, ui-impl-2, UI.
- Adopt shared list rows/stepping/age formatting in What Hull has learned where still hand-rolled. #635, ui-impl, UI.
- Replace remaining hand-rolled shell focus-cycle/seat-index clamps with the scoped shared navigation helpers. #635, ui-impl-2, UI.
- Extend shared loading/empty/error states beyond Routines to Inbox, project home and seat view; #643 is Routines-only. #635/#643, ui-impl, UI.
- Give Inbox answer choices at least CONTROL_HEIGHT and a choice treatment rather than input-like thin borders (comment 6413642875). #640, ui-impl, UI.
- Give Inbox Snooze visible button treatment at rest (comment 6413642875). #640, ui-impl, UI.
- Cap the Inbox detail answer column at a readable width on wide windows (comment 6413642875). #640, ui-impl, UI.
- Restyle passive Hull/seat chips as metadata instead of bordered controls, unless a real action is supplied (comment 6416982452). #650, ui-impl-2, UI.

Reconciled through #652 at merge `f5320758`: #580 closes the old #550 first-row focus nit; #615/#635 supply offscreen hover/held-press capture; #623 closes all #622 page-token follow-ups and the later named-64-token request; #621 closes its initial singular/banner/group-gap/raw-token notes; #629 closes #616 conflict wording, and merged Undo uses theme tokens; #650 closes #599 pending-control feedback and composer traversal. #652 delivers the selected-project event consumer, with reviewer-cleared retry and stale-selection regressions at `761b1bb9` and designer-attributed Home state update/busy evidence at `54bdbed6`. The follow-on A2 consumer change extends that same feed to selected Project Home metadata, Needs You, saved plans and selected SeatTodo plan projection. Its cursor-bearing seat snapshot is a lower-bound barrier, not an atomic composite: each section keeps independent failure and freshness state, and the page is acknowledged only after the required projections are available and applied. Broader A2 remains incomplete: global ProjectCreated/Archived/Reordered effects on project/sidebar lists and Inbox counts, Inbox/decision history, Routines, User Model and provider usage remain outside this selected-project batch. Startup, project switch/reselect, New Work project selection and explicit Retry loads remain as necessary baselines for independent reads. The separate 100 ms seat control-lease drain poll is not a project projection poll. No refresh path is proven safe to remove; main-lead owns the next scope decision.

Not on the list: #439 left no open nits (its last-run display shipped in #459).
