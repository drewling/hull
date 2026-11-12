# Sidebar

Job: "Go to any project and see what needs me." Hull chat and Inbox, then projects with the open project's seats. Settings and the Away switch sit at the bottom.
Primary action: Enter on a row opens it in the main area (Up/Down move between rows).

## Layout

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
A single 38px title row holds traffic lights, sidebar toggle and the project switcher (project name chip from 960px, mark and chevron only below); the switcher never moves into the rail or overlay; sidebar fill and divider start below it, with page headers in the content. Drag the edge from 220px to 360px while leaving 480px for content; double-click resets. Display only: agents manage pods, seats and missions, so there are no New or manage buttons and no row dragging. Missions are Active work rows on Project Home. Routines is in the project "..." menu and the palette; What Hull has learned is in the palette.

## States

| State | What shows |
|---|---|
| Counts | Inbox: global open-question count; the open project row: one rolled-up count. Zero or unknown shows nothing. |
| Seat row | One 30px line: seat role, then the current task in muted text when there is one. A dot only when Runtime confirms working. |
| Loading / error | Project rows real, seats "Loading seats...". Error: "Seats unavailable"; the project list shows "Could not load projects" with Retry. |
| Hidden / resized / narrow | Wide sidebar can hide or use a clamped in-session width, reset on launch. Below 960px the toggle opens or closes the overlay; the rail shows Hull, Inbox, seat initials, Away, Settings (the project switcher stays in the title row). Every rail item is the same 32px rounded box for hover, selected and focus; Away on is a filled box with the dot inside it. |
| Project actions "..." | Tooltip "Project actions". Items: Routines, Rename, divider, Archive (Restore if archived). Disabled with a loader while a project command runs. |

## Keys

Up/Down move between seats, Enter opens, Esc closes the narrow overlay, Cmd-Shift-O opens the project switcher, Cmd-\ toggles the sidebar or overlay; edge resize is mouse only. Focus is the ring, selection is the fill. Project menu: Up/Down, Enter runs, Esc closes.
Reference: [Writer agents](../references/mobbin/17-writer-agent-list.webp), [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp)
