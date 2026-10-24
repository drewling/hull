# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- Slices 01 to 03 are done. Work runs in numeric order: 04, 05, 06, 07, 08, 09 (headless CLI), 10 (seat harness tools). If a step is blocked, take the next independent step instead of waiting.
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg`, same file as `Hull-Icon/Assets/icon.svg`). The app UI has no H mark today, only the About screen shows a small raster. Tayo wants the H in the UI: render `icon.svg` directly (vector, sharp at any size, theme-tinted for light and dark) as the brand mark at the top of the sidebar, then in empty states, the splash and the sign-in callback page (slice 09 item 8). Add it in the PR that next touches the sidebar (ui-impl), small and in Zed/Zeron taste, not a separate task. Do not recolor or redraw it, and show a screenshot in the PR.
