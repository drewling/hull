# Sidebar

User job: "Go to any project and see what needs me." The sidebar is a standard collapsible tree: project, Missions with their slices, and a Seats roster. There is no Needs you child list. Inbox owns question lists and detail; Project Home keeps its Needs you list. Each project row retains one rolled-up open-question count. Missions, slices, pods and seats have no waiting-count badges. When multiple pods exist, group seats under their actual pod names and show an explicit Ungrouped group for seats without a pod. With one pod or none, show a flat Seats roster. Pods are roster groups, not a separate navigation level.

## Display only

Agents manage the team: they create, rename and remove pods, seats, missions and slices (Tayo, 2026-10-26). The sidebar shows the team and never edits it. No manage-pods screen, no New pod, New seat or New mission buttons, no rename, no drag to move a seat between pods. The one manual team control is a seat's provider and model: the seat row's `...` menu has "Change model", which opens the same provider and model picker the composer uses. The picker follows OpenCode's UI reference. Project rows keep their own menu (Rename, Archive/Restore), since a project is a folder, not part of the team. Project order is not editable from the sidebar.

## Words

Project is a folder or workspace. A mission has slices. A pod is a group of seats. A seat is one agent. These four words are the only labels the sidebar uses for structure.

## Tree

```
Inbox                                11
PROJECTS
v Hull                                4
  v Missions
    v hull-v1
        04 UI and seat view
  Seats
    PLATFORM
      Fix sidebar focus ...  Builder  [dot if working]
    REVIEW
      Review #580            Reviewer
    UNGROUPED
      No current task       Researcher
> Other project
Routines
What Hull has learned
```

1. **Project** (level 1). Chevron, folder icon, name, then its rolled-up open-question count on the right. Its `...` menu stays as is.
2. **Missions** (level 2 group). One row per mission: chevron and name. Expanded, it lists its slices (level 3) in order, with no waiting-count badges. Enter on a mission or slice opens it in the main area. Ad-hoc work does not appear here. It shows on project home under Active work.
3. **Seats** (level 2 group). Rows show current task first and role muted. Show a status dot only when Runtime confirms that the seat is working; show no dot for idle, unknown, unconfirmed or other non-working statuses. If there are multiple pods, group seats under their actual pod names and include an **Ungrouped** group for seats whose pod assignment is absent. These groups are within Seats, not a separate Pods navigation level. If there is one pod or none, list seats flat under Seats. No seat or pod group has a waiting-count badge.
4. **Small setups stay flat.** With one pod or no pods, do not add pod headings. When a project has no missions, skip the Missions group.

## Counts

The Inbox entry shows the global open-question count. Each project row shows one rolled-up count for its open questions. No other sidebar row has a waiting-count badge. Zero shows nothing. Counts use `META_SIZE` and `text_muted`; an unknown count shows nothing, never 0.

## Rows and indent

- Single-line rows use `SEAT_ROW_HEIGHT`, truncated with an ellipsis. Rows with a second line use `SIDEBAR_DETAIL_ROW_HEIGHT`. Seat rows always have two lines: the current task, or "No current task", followed by the seat name in `META_SIZE` and `text_muted`.
- A seat's status dot appears only for a confirmed working state. Idle, unknown, stale or otherwise unconfirmed status has no dot.
- Indent one `spacing::MD` (16 px) per level. The chevron sits in a fixed 16 px slot so names line up at each level whether or not the row has children.
- Chevron: `ChevronRight` closed, `ChevronDown` open, `text_faint`, rotating with the short theme transition. Group rows ("Missions", "Seats", and pod names when multiple pods exist) use `LABEL_SIZE` muted with no icon.
- Hover, selected and focus fill the full width with square corners, from `theme.rs`, same as every row today.
- Expanded state is remembered per project and per node across launches. Default: the current project open, Missions and Seats open, each mission and pod group closed unless it holds the selected item.

## Keyboard (tree pattern)

Up and Down move between visible rows. Right opens a closed row, or moves to its first child when open. Left closes an open row, or moves to the parent. Enter opens the row in the main area. Home and End go to the first and last row. Typing a letter jumps to the next row starting with it. Focus and selection look different: focus is the ring, selection is the fill.

## States

- **Loading:** project rows are real, children are skeleton rows. Counts stay blank until known.
- **Error:** an inline "Couldn't load seats" row with Retry under that project, nothing else changes. If pod grouping fails to load, keep the successfully loaded flat Seats roster rather than inventing groups.
- **Narrow rail (900 wide):** the rail shows project icons only. Their badge is the project's rolled-up count. Clicking opens the tree as an overlay.
- **Rail alignment:** Center the project switcher, navigation icons, seat status markers, and Settings control on one shared vertical axis. Keep Appearance in the switcher menu.
- **Titlebar boundary:** Start the compact rail divider below the titlebar, clear of the macOS traffic lights.

## Project actions menu (open state)

The `...` button opens a popover menu, also available from the project row's context menu. The menu retains Rename and Archive/Restore. Project order follows Runtime's list order and cannot be changed from the sidebar. The menu does not reveal the project folder in Finder; Project Home's folder path remains the route for opening it.

- **Trigger.** The `...` button at the right of the project row, tooltip and accessible name "Project actions". Hidden until row hover, row selected, keyboard focus or menu open, as today. While the menu is open it stays visible with the selected fill.
- **Surface.** gpui-component popover menu anchored below the trigger, right edge aligned to the trigger, `SURFACE_RADIUS`, 1 px `border`, `raised` fill, shadow as other popovers. Width fits the longest label, minimum 160 px. Items at `CONTROL_HEIGHT` 28, `BODY_SIZE`, `spacing::SM` side padding, full-width hover on the item. No icons. The tree below does not move.
- **Items, in order.** 1 Rename. Divider. 2 Archive (Restore for an archived project).
- **Destructive styling.** None. Archive is reversible, so it keeps normal ink, not red, and needs no confirm. If a delete is ever added it goes last, red, with its own divider and a confirm.
- **Disabled.** Both actions are disabled while a project command runs, with the shared loader on the trigger.
- **Keyboard.** Enter or Space on the focused trigger opens it with focus on Rename. Up and Down move, Enter runs and closes, Esc closes and returns focus to the trigger, Tab closes. Typing a letter jumps to the item starting with it. Menu stays open on hover-out until a click outside or Esc.
- **Rename** closes the menu and opens the existing rename dialog.
- **Evidence.** Window-only light and dark frames from the shared dev build showing the two remaining menu actions, the Archive/Restore state, and keyboard focus on an item.

Visual comparisons: [Writer agents](../references/mobbin/17-writer-agent-list.webp) and [Gorgias overview](../references/mobbin/13-gorgias-project-overview.webp), and the gpui-component popover menu (read only). Code: `crates/app/src/shell/sidebar_project_menu.rs` (`project_actions_menu`), wired from `sidebar_rendering.rs`.

## Data today

- Runtime roster data now projects pod names and seat pod IDs. Group by returned pod names only when multiple pods exist; show unassigned seats under Ungrouped and never expose raw pod IDs. With one or no pods, keep seats flat.
- Runtime projects missions and slices. Render the returned tree and confirmed working status only; do not infer missing ancestry or state. Only confirmed working seats get a status dot.
- Keep loading, error, empty and keyboard states honest. If roster membership is unresolved, do not guess a pod assignment.

## Agent list polish

Reference: [Writer agent list](../references/mobbin/17-writer-agent-list.webp).

Inspiration only. Kept: small muted section labels for Missions and Seats. Not adopted: a "+" on every section label (New work is the one create action), a tab title row, sort and filter toolbar, and a card grid. A card grid with avatar, one-line description and a time, owner and tag footer is the model to try if Seats ever need a grid view, but Project home stays as decided (option B) and no grid is planned.
