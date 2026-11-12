# Sidebar

Job: "Go to any project and see what needs me." Hull chat and Inbox, then projects with the open project's seats. Settings and the Away switch sit at the bottom.
Primary action: Enter on a row opens it in the main area (Up/Down move between rows).

## Layout

A single 38px title row holds traffic lights, the sidebar toggle, and the project switcher when expanded.
Sidebar fill and its divider begin below the title row; page headers remain in the content area.
Drag the sidebar edge between 220px and 360px while leaving at least 480px for content; double-click resets.

```text
Hull
Inbox                                11
PROJECTS
v Hull                                4   [...]
    Builder   Fix sidebar focus
  * Reviewer  Review the project PR
    Lead
> Other project
I'm away                          [switch]
Settings
```
Display only: agents create, rename and remove pods, seats and missions, so there are no New or manage buttons and no drag. Missions are Active work rows on Project Home. Routines is in the project "..." menu and the palette; What Hull has learned is in the palette.

## States

| State | What shows |
|---|---|
| Counts | Inbox: global open-question count; the open project row: one rolled-up count. Zero or unknown shows nothing. |
| Seat row | One 30px line: seat role, then the current task in muted text when there is one. A dot only when Runtime confirms working. |
| Loading / error | Project rows real, seats "Loading seats...". Error: "Seats unavailable"; the project list shows "Could not load projects" with Retry. |
| Hidden | The sidebar is hidden at wide widths; below 960px the toggle opens or closes the overlay. |
| Resized | The expanded sidebar uses its clamped in-session width and resets on launch. |
| Narrow rail (below 960 wide) | Icons only: project switcher, Hull, Inbox, seat initials, Away, Settings. |
| Project actions "..." | Tooltip "Project actions". Items: Routines, Rename, divider, Archive (Restore if archived). Disabled with a loader while a project command runs. |

## Keys

Up/Down move between seats, Enter opens, Esc closes the narrow overlay, Cmd-Shift-O opens the project switcher. Focus is the ring, selection is the fill. Project menu: Up/Down, Enter runs, Esc closes.
Cmd-\ toggles the sidebar or narrow overlay; edge resize is mouse only.
Reference: [Writer agents](../references/mobbin/17-writer-agent-list.webp), [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp)
