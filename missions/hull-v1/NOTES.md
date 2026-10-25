# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- Slices 01 to 03 are done. Work runs in numeric order: 04, 05, 06, 07, 08, 09 (headless CLI), 10 (seat harness tools), 11 (UI polish pass), 12 (harness completeness). If a step is blocked, take the next independent step instead of waiting. The remaining acceptance and documentation queue is in [PROGRESS.md](PROGRESS.md#after-slice-11).
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg`, same file as `Hull-Icon/Assets/icon.svg`). The app UI has no H mark today, only the About screen shows a small raster. Tayo wants the H in the UI: render `icon.svg` directly (vector, sharp at any size, theme-tinted for light and dark) as the brand mark at the top of the sidebar, then in empty states, the splash and the sign-in callback page (slice 09 item 8). Add it in the PR that next touches the sidebar (ui-impl), small and in Zed/Zeron taste, not a separate task. Do not recolor or redraw it, and show a screenshot in the PR.

## Open nits

Parked review and design follow-ups. One line each: item, PR it came from, owner, UI or not. UI items go to slice 11. Non-UI items fold into the next PR that touches the file. Delete the line in the PR that fixes it. The reviewer keeps this list current.

- Radius rule on the learned preferences card and rows (full-width square rows, `SURFACE_RADIUS` surfaces), per radius notes comment 6393660409. #456, ui-impl-2, UI (slice 11).
- Radius note 15: square full-width Routines rows, `SURFACE_RADIUS` for editor and delete confirm (comment 6392727093). #459, ui-impl-2, UI (slice 11).
- Routine editor: attach a window-only row hover crop. #459, ui-impl-2, UI.
- Capture-only forced-hover hook so row hover can be captured without a real pointer. #465, ui-impl, not UI (capture tooling).
- Inbox retry: put Retry inline next to the "retry" message (it renders below the answer options, off screen at 900 tall) and add it to the key hint, for example R. #458 (comment 6394944481), core-impl, UI.
- Inbox retry copy says "Retry" twice. Use one sentence, for example "Couldn't confirm the result. Retry is safe and won't answer twice." #458, core-impl, UI.
- Inbox: disable Accept and Reject while a retry is pending, or make them retry, so a second answer cannot race it. #458, core-impl, UI.
- Inbox "Accepted:" banner never clears. Fade it or clear it on the next action, like the Saved notice nit. #458, core-impl, UI.
- README `learned.png` shows capture-seed text ("intentionally long capture example", "In review situation N"). The seed text is fixed in #478, so retake the image. #476, design-designer, not UI.
- README `composer.png` shows a "Model unavailable" chip. Consider a signed-in capture. #476, design-designer, not UI.
- README lists routine catch-up as "not there yet" while the code is on main. Re-check when slice 05 PROGRESS is refreshed. #476, design-designer, not UI.
- Seat plan scroll cue counts wrong (says "Scroll to see 8 more steps" with 6 of 12 visible) and stays at the end of the list. Count the hidden steps or say "More steps below" and hide it at the bottom. #514, core-impl-2, UI.
- Project home prints every step of every seat plan. Give each seat one summary row (seat, "1 of 12 complete · Blocked", current step) that opens the seat. #514, core-impl-2, UI.
- Project home failed plan read shows four identical "Unavailable" cards. Use one error line for the section with Retry. #514, core-impl-2, UI.
- Seat view plan error line is plain red text. Use the same error row as the home sections. #514, core-impl-2, UI.
- Seat view: Tab from the sidebar shows no focus ring on the Work plan header, Refresh or the tab buttons (frames identical across Tab and Enter, same before #514). Give the seat view a visible keyboard path. Found reviewing #514, UI.
- Seat control drain watch: a failing snapshot load retries forever with no user feedback, and the 100ms full `load_project` poll should back off. #513, ui-impl, not UI (logic).
- Update now (learned screen): style the update error as an error with a next step, and drop the "project seat" wording in "A project seat could not be prepared for the update." #500, core-impl, UI.
- Learned screen: the "Show all 5" label starts 8pt right of the evidence text (ghost button x padding). When the Saved notice clears, the list jumps up one line, so reserve the line or fade in place. #511, ui-impl-2, UI.
- Seat control from the palette: Cmd-Shift-T on project home gives no feedback because `palette_notice` renders only inside the palette. "Enable runtime actions" is jargon, "Confirm takeover" reads like an error, and the "Open selected seat" detail line repeats itself. Check that "Taking control..." settles to the controlling state or an error. Also prove a successful Hand back. #506, ui-impl, UI.

Not on the list: #439 left no open nits (its last-run display shipped in #459).
