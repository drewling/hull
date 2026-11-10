# Sidebar

Job: "Go to any project and see what needs me." A collapsible tree of projects, their Missions with slices, and a Seats roster, plus Inbox, Routines and What Hull has learned.
Primary action: Enter on a row opens it in the main area (Up/Down move between rows).

## Layout

```text
Inbox                                11
PROJECTS
v Hull                                4   [...]
  v Missions
    v hull-v1 > 04 UI and seat view
  Seats
    PLATFORM (pods only if 2+)
      Fix sidebar focus  Builder [dot]
    UNGROUPED  No current task  Researcher
> Other project
Routines
What Hull has learned
```
Display only: agents create, rename and remove pods, seats, missions and slices, so there are no New or manage buttons and no drag. The one manual team control is the seat row's "..." menu "Change model", which opens the composer's provider and model picker. Pods are roster groups, not a nav level. Ad-hoc work shows on Project Home under Active work.

## States

| State | What shows |
|---|---|
| Counts | Inbox: global open-question count; each project row: one rolled-up count; no other badges. Zero or unknown shows nothing. |
| Seat row | Two lines: current task (or "No current task"), then the seat name muted. Status dot only when Runtime confirms working. |
| Small setup | One pod or none: flat Seats, no pod headings. No missions: skip the Missions group. Multiple pods: pod names plus Ungrouped; never raw pod IDs, never a guessed assignment. |
| Loading / error | Project rows real, children skeleton, counts blank. Error: inline "Couldn't load seats" row with Retry under that project. If only pod grouping fails, keep the flat roster. |
| Partial/unknown/long | Render only the returned tree and confirmed status, never infer. Empty groups are omitted; long rows truncate with an ellipsis. |
| Narrow rail (900 wide) | Project icons only, badge is the rolled-up count; click opens the tree as an overlay. Icons, markers and Settings share one vertical axis; rail divider starts below the traffic lights. |
| Project actions "..." | Tooltip "Project actions". Shown on hover, selection, focus or while open. Popover items: Rename, divider, Archive (Restore if archived). No icons, no red, no confirm. Both disabled with a loader while a project command runs. Rename opens the rename dialog. No Finder reveal; project order is not editable. |
| Expanded state | Remembered per project and node. Default: current project open, Missions and Seats open, mission and pod groups closed unless holding the selection. |

## Keys

Up/Down move, Right opens or goes to first child, Left closes or goes to parent, Enter opens, Home/End first/last, a letter jumps to the next row starting with it. Focus is the ring, selection is the fill. Project menu: Enter/Space on trigger opens on Rename, Up/Down, Enter runs, Esc closes and refocuses the trigger, Tab closes.
Reference: [Writer agents](../references/mobbin/17-writer-agent-list.webp), [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp)
