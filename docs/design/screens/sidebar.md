# Sidebar
Job: "Go to any project and see what needs me." Hull chat and Inbox, then projects with the open project's seats. The Away switch, available Briefing and Settings sit at the bottom.
Primary action: Enter on a row opens it in the main area (Up/Down move between rows).

## Layout

```text
o o o  [|]  [folder] Project      v
[H] Hull chat
Inbox                                11
Projects
[open]   Recent project               4   [...]
    Lead
    Build
    Builder   Fix sidebar focus
    Review
  * Reviewer  Review the project PR

[folder] Other project
---------------------------------------
I'm away                          [switch]
Briefing
Settings
```
The sidebar is one full-height surface: its top 38px hold the window controls, sidebar toggle and project switcher, which fills the rest of that row (folder icon, name, chevron) and never crosses the sidebar edge; when the whole project name does not fit, the folder icon gives it its place. The content column has no divider under its title strip. A seat's 49px header sits in the strip, with no empty band above it; when the sidebar is collapsed or narrow its breadcrumb starts past the window controls and switcher. Nothing else in a transcript, the turn navigator included, draws under those controls. Pane dividers, between the Inbox list and its question or beside the file viewer, run through the strip to the window's top edge. Scrolling content runs to the window's top edge with no fade; a view with a header ends at the header's rule. Collapsed, the 48px rail starts below the title strip, which is then content background with the toggle and switcher in it. Every row is 28px with a 2px gap (30px pitch) from Hull chat to Settings; an open project's seats are followed by 8px more before the next project. There are two left edges: icons and the Projects header, then labels, seat icons and pod names. Drag the expanded edge from 220px to 360px while leaving 480px for content; double-click resets; the width is kept for the session while collapsed. Display only: agents manage pods, seats and missions, so there are no New or manage buttons and no row dragging. Missions are Active work rows on Project Home. Routines is in the project "..." menu and the palette; Learned is in the palette.

## States
| State | What shows |
|---|---|
| Counts | Inbox: global open-question count; the open project row: one rolled-up count. Zero or unknown shows nothing. |
| Briefing | When a previous Away interval is available, Briefing is a separate footer row; on load failure it says Retry. The collapsed rail shows the briefing icon. |
| Highlight | Hover, pressed and selected rows in the sidebar and Settings sidebar are a translucent tint, so the blur shows through: black 4% / 7.5% in light, white 5.5% / 12.5% in dark (`Theme::sidebar_tints`). Over the solid surface (compact overlay) they land on the solid hover and selected colours. Increase contrast and Reduce transparency use the solid colours. Buttons on a row add no grey of their own. Lists on solid backgrounds, popups and the title row stay solid. |
| Trailing edge | Every count, dot and the Away switch ends 10px inside its row; an icon button's glyph ("...", close briefing, add project) ends there too. Selecting or hovering a row moves nothing: "..." sits to the left of a project row's count, dot or "Archived", and takes the edge only when the row has none. |
| Footer | A hairline separates it from the project list. The Away switch is 28×16. |
| Text | Every row is body size (13px), project names included; counts and task text are meta size. |
| Row tooltips | Seat and rail rows open their tooltip to the right of the row, never over the rows below. A wide seat row's tooltip says only its status and how long ago it was active ("Working", "Idle, 2h", "Not started"); a rail row, which shows only the icon, gives name and status. |
| Project order | Most recent message from you first; a new project starts at the top, archived ones stay last. Seats and pods keep their order. |
| Open project | The open-folder icon in muted text; closed projects show a faint closed folder. |
| Seat row | One 28px line: seat role, then the current task in muted text when there is one. A dot only when Runtime confirms working. Every row's hover and selected fill is rounded (6px) and inset 8px from the sidebar edges, with 8px above the first row; seat icons line up under project names so indentation never accumulates; the same in light and dark. |
| Pods | Seats without a pod first, then each pod's name as a quiet 24px label (11px faint text aligned with the seat icons, the same style as Projects) above its seats. Labels are display only: no count, not focusable, and Up/Down move between seats. Long seat names truncate with an ellipsis and keep the icon's width. |
| Unread reply | A seat with a reply to the user that they have not seen shows the Hull row's 6px accent dot at the trailing end of its row, and top-right of its rail button. A closed project holding one shows the same dot before its trailing actions; an open project shows it on the seat only. Teammate-to-teammate replies never mark. Opening the chat with Hull in front clears it; it survives a restart. While the seat (or closed project) is working, the working dot shows instead. The row's accessibility label adds “Unread reply”. The Inbox keeps its number, so a dot is never a count. |
| New seat | A seat added while the window is open grows from 0 to its row height and fades in over 180ms on the enter easing (theme motion tokens); rows below slide down with it. Seats listed on launch, on a project switch or when returning to a project appear at once, and with Reduce Motion the new row appears at once. |
| Empty seats | Show “No seats yet” under the open project only after its roster loads empty. Collapsed folders show the same bottom-right dot as seat icons while any team member runs. Include “Working” in the accessible name and keep the label in place. Expanded projects use only the seat dots. See [Sidebar footer](../previews/sidebar-footer-briefing-light.png). |
| Loading / error | Project rows real, seats "Loading seats...". Error: "Seats unavailable"; the project list shows "Could not load projects" with Retry. |
| Expanded / collapsed / narrow | Collapsed is always the 48px rail (Hull, Inbox, seat symbols, Away, Briefing when available, Settings); expanded is the full sidebar, inline from 960px and an overlay over the rail below it. The toggle collapses or expands at any width; its tooltip and accessibility label read "Collapse sidebar (⌘\\)" while expanded and "Expand sidebar (⌘\\)" while collapsed (never "Hide"). Resizing applies to the expanded inline sidebar only. Every rail item is the same 32px rounded box for hover, selected and focus; Away on is a filled box with the dot inside it. |
| Project actions "..." | Tooltip "Project actions". Items: Stop team (⌘.) and a divider while a seat in the project is running, Routines, Rename, divider, Archive (Restore if archived). The divider stays fixed. A keyboard-selected item takes the shared selected fill with no ring; hover takes the hover fill. Disabled with a loader while a project command runs. It is a Quiet icon button. Its glyph ends on the trailing edge, or sits left of the row's count or dot; the menu follows the button. |

## Keys

Up/Down move between seats, Enter opens, Esc closes the overlay and returns focus to the toggle, Cmd-Shift-O opens the project switcher, Cmd-\ collapses or expands the sidebar at any width and leaves focus where it was; edge resize is mouse only. Focus is the ring, selection is the fill. Project menu: Up/Down moves the selected fill, Enter runs, Esc closes.
Reference: [Writer agents](../references/mobbin/17-writer-agent-list.webp), [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp)
