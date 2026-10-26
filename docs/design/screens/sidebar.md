# Sidebar

User job: "Go to any project and see what needs me." The sidebar is a standard collapsible tree (Tayo, 2026-10-26): project, then its missions with their slices, then its pods with their seats. Nothing new to invent. References: Zed's threads sidebar (project groups with a chevron, a waiting count on the header, 20 px indent per level in its panels), Linear's sidebar (a team expands to its views), and the WAI-ARIA tree view pattern for keyboard behaviour.

## Display only

Agents manage the team: they create, rename and remove pods, seats, missions and slices (Tayo, 2026-10-26). The sidebar shows the team and never edits it. No manage-pods screen, no New pod, New seat or New mission buttons, no rename, no drag to move a seat between pods. The one manual team control is a seat's provider and model: the seat row's `...` menu has "Change model", which opens the same provider and model picker the composer uses. Project rows keep their own menu (Rename, Archive, Settings, Open in Finder), since a project is a folder, not part of the team.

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
  v Pods
    v build                           1
        Fix sidebar focus ...  Builder
        Review #580            Reviewer
    > design
> Other project
Routines
What Hull has learned
```

1. **Project** (level 1). Chevron, folder icon, name, then its needs-you count on the right. Its `...` menu stays as is.
2. **Needs you** (level 2), first under the project, shown only when the count is above zero. Enter opens the Inbox filtered to the project.
3. **Missions** (level 2 group). One row per mission: chevron, name and its rolled-up count. Expanded, it lists its slices (level 3) in order, each with its own count. Enter on a mission or slice opens it in the main area. Ad-hoc work does not appear here. It shows on project home under Active work.
4. **Pods** (level 2 group). One row per pod: chevron, pod name and its rolled-up count. Expanded, its seats (level 3). Seat rows keep fix item 4: one line, current task title first, role muted, status dot on the left.
5. **Small setups stay flat.** When a project has one pod or none, skip the Pods group and the pod row, and list the seats straight under the project as "Seats". When a project has no missions, skip the Missions group.

## Counts

Each row's count is the sum of the open questions at or below it, so a collapsed row still tells you something needs you. The project and its Needs you row show the project total. A mission, slice or pod shows only the questions raised by its own work or seats, so those can add up to less than the project total. Zero shows nothing. Counts use `META_SIZE`, `text_muted`, and turn `status_waiting` only on the row that owns the question. An unknown count shows nothing, never 0.

## Rows and indent

- One height for every row: `sidebar::ROW_HEIGHT`, single line, truncated with an ellipsis.
- Indent one `spacing::MD` (16 px) per level. The chevron sits in a fixed 16 px slot so names line up at each level whether or not the row has children.
- Chevron: `ChevronRight` closed, `ChevronDown` open, `text_faint`, rotating with the short theme transition. Group rows ("Missions", "Pods", "Seats") use `LABEL_SIZE` muted with no icon.
- Hover, selected and focus fill the full width with square corners, from `theme.rs`, same as every row today.
- Expanded state is remembered per project and per node across launches. Default: the current project open, Missions and Pods open, each mission and pod closed unless it holds the selected item or has a count.

## Keyboard (tree pattern)

Up and Down move between visible rows. Right opens a closed row, or moves to its first child when open. Left closes an open row, or moves to the parent. Enter opens the row in the main area. Home and End go to the first and last row. Typing a letter jumps to the next row starting with it. Focus and selection look different: focus is the ring, selection is the fill.

## States

- **Loading:** project rows are real, children are skeleton rows. Counts stay blank until known.
- **Error:** an inline "Couldn't load seats" row with Retry under that project, nothing else changes.
- **Narrow rail (900 wide):** the rail shows project icons only. Their badge is the project's rolled-up count. Clicking opens the tree as an overlay.

## Data today

- Seats carry a `PodId` but pod names are not projected yet (`SeatView.pod` is `Unsupported` in the store). Until a pod name exists, every project renders as flat Seats. Do not show raw pod ids.
- Missions and slices exist in the store (`CreateMissionInput`, `CreateSliceInput`), but there is no per-project listing projection yet. Until there is, hide the Missions group. Do not fake it.
- Build the tree, counts, flat-seat rule and keyboard now. The pod and mission levels light up when their projections land, with no further layout work. The two projections (pod name per seat, missions and slices per project with counts) are core runtime work, assigned by main-lead.
