# Hull v1 notes

Restart path: read `AGENTS.md`, then `docs/design/ia.md`, then the active slice's `PROGRESS.md` "Next" list. Take the first unclaimed step.

Reset 2026-10-23 21:23Z: every order, PR, branch, queue item, deadline or plan item from before this is void. Only what is on main counts.

- Slices 01 to 03 are done. Work runs in numeric order: 04, 05, 06, 07, 08, 09 (headless CLI), 10 (seat harness tools). If a step is blocked, take the next independent step instead of waiting.
- Tayo judges only the running app, at the Zed and Zeron bar.
- Decisions made for Tayo are in `DECISIONS.md`.
- Brand mark: the Hull icon is in `assets/icon/` (`Hull.icon`, `icon.svg` from `Hull-Icon/Assets/icon.svg`) and is already used for the app bundle and About screen. Use it wherever Hull identifies itself and it is missing: window and dock icon in dev builds, empty states, the sign-in callback page (slice 09 item 8), the splash. Small additions in the PR that touches that screen, not a separate task. Do not recolor or redraw it.
