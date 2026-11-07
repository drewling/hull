# Sidebar

User job: "Go to any project and see what needs me." The sidebar is a standard collapsible tree: project, then Needs you, Missions with their slices, and a Seats roster. When multiple pods exist, group seats under their actual pod names and show an explicit Ungrouped group for seats without a pod. With one pod or none, show a flat Seats roster. Pods are roster groups, not a separate navigation level.

## Display only

Agents manage the team: they create, rename and remove pods, seats, missions and slices (Tayo, 2026-10-26). The sidebar shows the team and never edits it. No manage-pods screen, no New pod, New seat or New mission buttons, no rename, no drag to move a seat between pods. The one manual team control is a seat's provider and model: the seat row's `...` menu has "Change model", which opens the same provider and model picker the composer uses. Project rows keep their own menu (Rename, Archive/Restore), since a project is a folder, not part of the team. Project order is not editable from the sidebar.

## Words

Project is a folder or workspace. A mission has slices. A pod is a group of seats. A seat is one agent. These four words are the only labels the sidebar uses for structure.

## Tree

```
Inbox                                11
PROJECTS
v Hull                                4
    Needs you                         4      (only when non-zero)
  v Missions
    v hull-v1                         1
        04 UI and seat view
        12 Harness completeness       1
  Seats
    PLATFORM
      Fix sidebar focus ...  Builder
    REVIEW
      Review #580            Reviewer
    UNGROUPED
      No current task       Researcher
> Other project
Routines
What Hull has learned
```

1. **Project** (level 1). Chevron, folder icon, name, then its needs-you count on the right. Its `...` menu stays as is.
2. **Needs you** (level 2), first under the project, shown only when the count is above zero. It lists up to five open questions, each a full-row button (who asks and waiting time) that opens that question in the Inbox. When more exist than the five shown, a muted "N more in Inbox" row follows, full-row hover and focus, and opens the Inbox filtered to the project. N appears only when every question is loaded. When more pages exist the row reads "More in Inbox" with no number, and the heading shows no count.
3. **Missions** (level 2 group). One row per mission: chevron, name and its rolled-up count. Expanded, it lists its slices (level 3) in order, each with its own count. Enter on a mission or slice opens it in the main area. Ad-hoc work does not appear here. It shows on project home under Active work.
4. **Seats** (level 2 group). Rows show current task first, role muted, and status dot on the left. If there are multiple pods, group seats under their actual pod names and include an **Ungrouped** group for seats whose pod assignment is absent. These groups are within Seats, not a separate Pods navigation level. If there is one pod or none, list seats flat under Seats.
5. **Small setups stay flat.** With one pod or no pods, do not add pod headings. When a project has no missions, skip the Missions group.

### Question rows under Needs you

When Needs you is expanded it lists the open questions, newest first, with a "N more in Inbox" row after the first few.

- **Title.** Same size and weight as a seat name in the same sidebar. Never smaller, so a question reads at least as strongly as the seat that asked it.
- **Who asks.** A second line under the title in `META_SIZE`, `text_muted`: "{Seat name} asks". One line, truncated with an ellipsis. The row uses `SIDEBAR_DETAIL_ROW_HEIGHT`, like a seat row with a second line. If the asker is unknown, show no second line and keep the row at `SEAT_ROW_HEIGHT`. Never write "Unknown".
- **Count.** Only the row that owns the question shows the `status_waiting` count.
- **States.** Hover fills the full row, selected and pressed as other rows, and a visible keyboard focus ring on question rows and the "more" row. Enter opens that question in the Inbox. The "more" row opens the Inbox filtered to the project.

## Counts

Each row's count is the sum of the open questions at or below it, so a collapsed row still tells you something needs you. The project and its Needs you row show the project total. A mission, slice, pod group, or Ungrouped group shows only the questions raised by its own work or seats, so those can add up to less than the project total. Zero shows nothing. Counts use `META_SIZE`, `text_muted`, and turn `status_waiting` only on the row that owns the question. An unknown count shows nothing, never 0.

## Rows and indent

- Single-line rows use `SEAT_ROW_HEIGHT`, truncated with an ellipsis. Rows with a second line use `SIDEBAR_DETAIL_ROW_HEIGHT`. Seat rows always have two lines: the current task, or "No current task", followed by the seat name in `META_SIZE` and `text_muted`.
- Indent one `spacing::MD` (16 px) per level. The chevron sits in a fixed 16 px slot so names line up at each level whether or not the row has children.
- Chevron: `ChevronRight` closed, `ChevronDown` open, `text_faint`, rotating with the short theme transition. Group rows ("Missions", "Seats", and pod names when multiple pods exist) use `LABEL_SIZE` muted with no icon.
- Hover, selected and focus fill the full width with square corners, from `theme.rs`, same as every row today.
- Expanded state is remembered per project and per node across launches. Default: the current project open, Missions and Seats open, each mission and pod group closed unless it holds the selected item or has a count.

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

Sources: the left rails in [unify-agent-home](../references/unify-agent-home.jpg) and [plane-project-overview](../references/plane-project-overview.jpg), and the gpui-component popover menu (read only). Code: `crates/app/src/shell/sidebar_project_menu.rs` (`project_actions_menu`), wired from `sidebar_rendering.rs`.

## Data today

- Runtime roster data now projects pod names and seat pod IDs. Group by returned pod names only when multiple pods exist; show unassigned seats under Ungrouped and never expose raw pod IDs. With one or no pods, keep seats flat.
- Runtime projects missions and slices. Render the returned tree and statuses only; do not infer missing ancestry or state.
- Keep loading, error, empty and keyboard states honest. If roster membership is unresolved, do not guess a pod assignment.

## Polish picks from Tayo's Agents layout reference (2026-11-07)

Reference: [image](../references/tayo-agents-page-grid.png).

Inspiration only. Kept: small muted section labels already used for Needs you, Missions and Seats. Not adopted: a "+" on every section label (New work is the one create action), a tab title row, sort and filter toolbar, and a card grid. A card grid with avatar, one-line description and a time, owner and tag footer is the model to try if Seats ever need a grid view, but Project home stays as decided (option B) and no grid is planned.
