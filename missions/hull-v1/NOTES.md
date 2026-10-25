# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- Slices 01 to 03 are done. Work runs in numeric order: 04, 05, 06, 07, 08, 09 (headless CLI), 10 (seat harness tools), 11 (UI polish pass), 12 (harness completeness). If a step is blocked, take the next independent step instead of waiting. The remaining acceptance and documentation queue is in [PROGRESS.md](PROGRESS.md#after-slice-11).
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg`, same file as `Hull-Icon/Assets/icon.svg`). The app UI has no H mark today, only the About screen shows a small raster. Tayo wants the H in the UI: render `icon.svg` directly (vector, sharp at any size, theme-tinted for light and dark) as the brand mark at the top of the sidebar, then in empty states, the splash and the sign-in callback page (slice 09 item 8). Add it in the PR that next touches the sidebar (ui-impl), small and in Zed/Zeron taste, not a separate task. Do not recolor or redraw it, and show a screenshot in the PR.

## Open nits

Parked review and design follow-ups. One line each: item, PR it came from, owner, UI or not. UI items go to slice 11. Non-UI items fold into the next PR that touches the file. Delete the line in the PR that fixes it. The reviewer keeps this list current.

- Capture-only forced-hover hook so row hover can be captured without a real pointer. #465, ui-impl, not UI (capture tooling).
- Inbox retry: put Retry inline next to the "retry" message (it renders below the answer options, off screen at 900 tall) and add it to the key hint, for example R. #458 (comment 6394944481), core-impl, UI.
- Inbox retry copy says "Retry" twice. Use one sentence, for example "Couldn't confirm the result. Retry is safe and won't answer twice." #458, core-impl, UI.
- Inbox: disable Accept and Reject while a retry is pending, or make them retry, so a second answer cannot race it. #458, core-impl, UI.
- Inbox "Accepted:" banner never clears. Fade it or clear it on the next action, like the Saved notice nit. #458, core-impl, UI.
- README `learned.png` shows capture-seed text ("intentionally long capture example", "In review situation N"). The seed text is fixed in #478, so retake the image. #476, design-designer, not UI.
- README `composer.png` shows a "Model unavailable" chip. Consider a signed-in capture. #476, design-designer, not UI.
- README lists routine catch-up as "not there yet" while the code is on main. Re-check when slice 05 PROGRESS is refreshed. #476, design-designer, not UI.
- Home seat plan summary row label sits about 8px right of the Seats rows above it, and is 57pt tall against 36pt. Build it from the same full-width row with the status dot. #520, design-designer, UI.
- Seat plan "More steps below" cue is missing on the first frame after opening a seat, and refreshes only on wheel scroll, so scrollbar drag and keyboard leave it stale. Recompute on render or on any scroll. #520, review-reviewer, UI.
- Seat view: Tab from the sidebar shows no focus ring on the Work plan header, Refresh or the tab buttons (frames identical across Tab and Enter, same before #514). Give the seat view a visible keyboard path. Found reviewing #514, UI.
- Seat control drain watch: a failing snapshot load retries forever with no user feedback, and the 100ms full `load_project` poll should back off. #513, ui-impl, not UI (logic).
- Update now (learned screen): style the update error as an error with a next step, and drop the "project seat" wording in "A project seat could not be prepared for the update." #500, core-impl, UI.
- Seat control from the palette: Cmd-Shift-T on project home gives no feedback because `palette_notice` renders only inside the palette. "Enable runtime actions" is jargon, "Confirm takeover" reads like an error, and the "Open selected seat" detail line repeats itself. Check that "Taking control..." settles to the controlling state or an error. Also prove a successful Hand back. #506, ui-impl, UI.
- Keyboard focus in the wide shell: when focus moves to the main pane it should land on the first row, not the pane outline only. Also check the light theme focus outline contrast against the pane background. #550 designer follow-ups, slice 11, UI.
- Project shell passes the host HOME through to commands. Decide whether a seat shell should get a project-scoped HOME. #521, core-impl-3, not UI.
- The seat skill tool is registered only when HOME is set, so a missing HOME silently removes skills. Return an honest unavailable reason instead. #518, core-impl, not UI.
- Unattended turn cap: no app screen or CLI command sets it yet (docs say so), and a landing call that still returns tool calls is ignored without a note to the seat. #525, core-impl-3, not UI.
- Palette ranking: description-only matches on user skills rank noisily for short queries like "review". Consider a minimum score or a cap per section. #527, core-impl, UI.
- Before-image capture reads an existing file whole before any size cap. Treat an over-cap file as snapshot unavailable when `project_edit` is wired to it. #534, core-impl-3, not UI.

Not on the list: #439 left no open nits (its last-run display shipped in #459).
