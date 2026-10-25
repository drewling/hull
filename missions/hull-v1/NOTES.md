# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- Slices 01 to 03 are done. Work runs in numeric order: 04, 05, 06, 07, 08, 09 (headless CLI), 10 (seat harness tools), 11 (UI polish pass), 12 (harness completeness). If a step is blocked, take the next independent step instead of waiting. The remaining acceptance and documentation queue is in [PROGRESS.md](PROGRESS.md#after-slice-11).
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg`, same file as `Hull-Icon/Assets/icon.svg`). The app UI has no H mark today, only the About screen shows a small raster. Tayo wants the H in the UI: render `icon.svg` directly (vector, sharp at any size, theme-tinted for light and dark) as the brand mark at the top of the sidebar, then in empty states, the splash and the sign-in callback page (slice 09 item 8). Add it in the PR that next touches the sidebar (ui-impl), small and in Zed/Zeron taste, not a separate task. Do not recolor or redraw it, and show a screenshot in the PR.

## Open nits

Parked review and design follow-ups. One line each: item, PR it came from, owner, UI or not. UI items go to slice 11. Non-UI items fold into the next PR that touches the file. Delete the line in the PR that fixes it. The reviewer keeps this list current.

- Enter (or Cmd+Enter) in "What should Hull know instead?" saves the correction, with a hint. #456 (comment 6393659138), ui-impl-2, UI.
- Pluralize "1 choices" after forgetting. #456, ui-impl-2, UI.
- Forget confirm states the impact, for example "Removes 6 choices from seeded-answers.md". #456, ui-impl-2, UI.
- Confidence chip fill on every belief row, not only the selected one. #456, ui-impl-2, UI.
- Tooltip on disabled "Update now": "Available when model updates ship". #456, ui-impl-2, UI.
- Anchor the "Saved" notice as a toast or header row and fade it. #456, ui-impl-2, UI.
- "Show all 5" left-aligned at `text_muted` with a hover state. #456, ui-impl-2, UI.
- User model capture seed: duplicate beliefs and "In review situation N" conditions. #456, ui-impl-2, not UI (capture seed).
- Radius rule on the learned preferences card and rows (full-width square rows, `SURFACE_RADIUS` surfaces), per radius notes comment 6393660409. #456, ui-impl-2, UI (slice 11).
- Routine last-run label: drop the raw UTC offset, show a time for today or a date for older runs, full timestamp in a tooltip. #459, ui-impl-2, UI.
- Routine row: separate schedule and seat, for example `Daily 9:00 AM PT · Builder`. #459, ui-impl-2, UI.
- Routine row at 900 width: Active and No next run beside the schedule, three lines not five. #459, ui-impl-2, UI.
- Routine editor: remove the duplicate Close text beside Cancel, use the dialog title token, attach a window-only row hover crop. #459, ui-impl-2, UI.
- Radius note 15: square full-width Routines rows, `SURFACE_RADIUS` for editor and delete confirm (comment 6392727093). #459, ui-impl-2, UI (slice 11).
- Capture-only forced-hover hook so row hover can be captured without a real pointer. #465, ui-impl, not UI (capture tooling).
- Inbox retry: put Retry inline next to the "retry" message (it renders below the answer options, off screen at 900 tall) and add it to the key hint, for example R. #458 (comment 6394944481), core-impl, UI.
- Inbox retry copy says "Retry" twice. Use one sentence, for example "Couldn't confirm the result. Retry is safe and won't answer twice." #458, core-impl, UI.
- Inbox: disable Accept and Reject while a retry is pending, or make them retry, so a second answer cannot race it. #458, core-impl, UI.
- Inbox "Accepted:" banner never clears. Fade it or clear it on the next action, like the Saved notice nit. #458, core-impl, UI.
- README `learned.png` shows capture-seed text ("intentionally long capture example", "In review situation N"). Swap for a cleaner seed after the #456 seed nit lands. #476, design-designer, not UI.
- README `composer.png` shows a "Model unavailable" chip. Consider a signed-in capture. #476, design-designer, not UI.
- README lists routine catch-up as "not there yet" while the code is on main. Re-check when slice 05 PROGRESS is refreshed. #476, design-designer, not UI.

Not on the list: #439 left no open nits (its last-run display shipped in #459).
