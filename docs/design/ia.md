# Hull app map

Owner: design.designer. Source: GOAL.md and Tayo's direction of 2026-10-23. UI references are the 30 screens in [`references/`](references/README.md), from Tayo's Mobbin AI Agents collection. The Reference column names the ones for each screen. They set the bar; they are not mockups to copy. Every UI PR names the job below that it serves.

**Whole screen first.** Before an implementer starts a new screen or a major change to one, the designer posts a one-page spec in `docs/design/screens/` as part of that slice. It covers the job, the one primary action, what is secondary or hidden, the type scale, the states, and a side-by-side against its references. Specs build from the [shared patterns](patterns.md). At each slice acceptance, the designer runs one full-screen pass against the reference for every screen the slice touched and adds what it finds to the fix list in `missions/hull-v1/PROGRESS.md`. This is part of acceptance, not an extra gate.

Specs: [Seat view](screens/seat-view.md), [Sidebar](screens/sidebar.md), [Hull](screens/hull.md), [No project](screens/no-project.md).

## Structure

The sidebar holds the app-wide **Hull** conversation first, then Inbox, then **projects** as a collapsible tree ([spec](screens/sidebar.md)): each project has Missions (each mission expands to its slices) and a Seats roster. It has no Needs you child list. The Inbox keeps its global count; each project row keeps one rolled-up open-question count, while Missions, slices, pods and seats have no waiting-count badges. Routines and **What Hull has learned** each have one app-level entry after the projects. Learned offers This project and Everywhere scopes and is disabled with a hover tooltip when no project is available. With multiple pods, group seats under their actual pod and include an explicit **Ungrouped** group for seats with no pod. With one pod or none, list seats flat. Pods are not a navigation level. Agents manage the team, so the tree only displays it. The one manual team control is changing a seat's provider and model. The main area shows whatever is selected. Seat rows say what the seat is doing (the current task title), with the role second. Show a status dot only for a seat confirmed to be working; show none for idle, unknown or unconfirmed status. Never "impl-2" alone, never a bare age, never "held". When the task is unknown, the row says "No current task", never an invented one.

## Radius and row treatment

Use `CONTROL_RADIUS` (6 px) for controls and `SURFACE_RADIUS` (8 px) for grouped or floating surfaces. Pills remain fully rounded. Interactive rows fill the available width and keep square corners for selected, hover, and focus treatments. Do not add one-off pixel radii.

## Screens
| Screen | User job | What it shows | Key actions | Reference |
|---|---|---|---|---|
| Launch | "Pick up where I left off" | The last project open in the main area, with the sidebar. The Inbox count is visible. | Cmd-K, Cmd-N | [searchable-agent-home](references/searchable-agent-home.jpg), [unify-agent-home](references/unify-agent-home.jpg) |
| Projects sidebar | "Go to any project and see what needs me" | See [the spec](screens/sidebar.md). Inbox with a global unanswered count. Projects as a tree, each with one rolled-up needs-you count. Expanded: Missions (slices inside) and Seats (task title first, then role; a dot only for a confirmed working seat). With multiple pods, group seats under actual pod names and show an explicit Ungrouped group for seats without a pod; with one pod or none, keep seats flat. Missions, slices, pods and seats have no waiting-count badges. Active work and question lists belong on Project home or in Inbox, not in the sidebar. Collapsed: project name plus its count. Footer: away switch and settings. | + New project. Enter opens. Rename inline by double-clicking the name or from the menu. Hover "..." menu: Rename, Archive (no confirm, Undo toast, "Archived" at the list end). Project order is not editable from the sidebar. Empty sections are hidden. Each section shows at most 5 rows. Other sections open the project home. Arrow keys per the tree pattern (Right opens or enters, Left closes or goes to the parent). States: empty, loading (skeleton rows, not zero), error (inline retry). | [unify-agent-home](references/unify-agent-home.jpg), [plane-project-overview](references/plane-project-overview.jpg), [replit-home-composer](references/replit-home-composer.jpg) (left rails) |
| Project home | "What is this project doing and what's stuck?" | Header with the name, the cost to date, and New work. Lead with one Active work list rather than separate work, seat and plan lists. Needs you and Routines provide supporting context when available. Seats remain accessible in the sidebar and plans from the relevant seat or work detail. No project open: use the shared [No project state](screens/no-project.md). | New work, open an item or a seat from the sidebar | [plane-project-overview](references/plane-project-overview.jpg), [searchable-getting-started](references/searchable-getting-started.jpg) |
| Seat view | "Watch a seat and talk to it" | See [the spec](screens/seat-view.md). One chat view, no tabs. Header with the task title, and a status chip. A collapsed plan strip, the chat, and a composer at the bottom. Messages send normally, and a mid-run message goes in for the next turn. | Type and Enter to send. Overflow: Copy seat ID. | [snowflake-agent-edits](references/snowflake-agent-edits.jpg), [plane-agent-chat](references/plane-agent-chat.jpg), [browserbase-agent-run-steps](references/browserbase-agent-run-steps.jpg), [gumloop-agent-asks-input](references/gumloop-agent-asks-input.jpg) |
| Hull | "Get things done across my projects by talking to Hull" | Tayo's primary surface, the conversation he uses most. The Hull lead (his PM, with the operator as sidekick) reads every project and passes work to project leads and seats, reporting results here. Separate from Inbox. Project leads and seats can also be talked to directly. | Ask for work, follow delegated work to its seat, retain an unsent draft across restart, open from the sidebar without changing the selected project. Empty state: "Start a conversation with Hull." | [plane-agent-chat](references/plane-agent-chat.jpg), [hilos-team-chat](references/hilos-team-chat.jpg), [searchable-agent-home](references/searchable-agent-home.jpg) |
| Inbox | "Answer what's blocking the team, fast" | A list grouped by project. Each row: who asks, what's blocked. Detail: the question, context and source, then Accept or edit. It keeps the draft and status for each question, and on an unknown commit it offers a Retry instead of claiming failure. Answered-for-you items show as Review. With no selected project, use the shared [No project state](screens/no-project.md); project-scoped tab empties remain as specced on the [Inbox screen](screens/inbox.md). | Accept (Enter), Retry when available (R), Edit, Snooze (H), J and K to move, Cmd-I to open Inbox | [gumloop-agent-asks-input](references/gumloop-agent-asks-input.jpg) (a question with choices, Reject and Submit) |
| New work | "Give work to a project without ceremony" | A composer sheet for an ad-hoc ask, with project, seat or auto, and model. Run now and Schedule are specced controls; Schedule's prompt layers remain a V1 follow-up. Defined and Open-ended mission modes are [specced](screens/new-work.md), not implemented. Further modes need their own user job. | Cmd-N, Cmd-Enter to start | [searchable-agent-home](references/searchable-agent-home.jpg), [unify-agent-home](references/unify-agent-home.jpg), [replit-home-composer](references/replit-home-composer.jpg) |
| Away briefing | "What happened while I was gone?" | When you're back: a short summary, decisions made for you and why (each one reviewable), what's still waiting, and what failed | Review a decision, undo where possible, open an item | [plane-project-overview](references/plane-project-overview.jpg), [mercury-setup-checklist](references/mercury-setup-checklist.jpg) |
| Routines | "Run this every morning, or once on Friday" | A list for each project: name, schedule, the seats, last run, next run, and where the result lands (the Inbox or the briefing) | New routine, Run now, Pause, Edit | [attio-create-task](references/attio-create-task.jpg) |
| What Hull has learned | "Review what Hull has learned for this project" | One app-wide navigation entry opens Learned with This project and Everywhere scopes. Load additional evidence on demand; preserve the existing entries and offer Retry if loading fails. When there is no project, a hover tooltip explains why the entry is unavailable. | Inspect a belief and its evidence, load more, retry | [plane-agent-chat](references/plane-agent-chat.jpg) (table) |
| Settings | "Set providers, models and autonomy" | Built: Providers (OpenAI and Anthropic sign-in, state, retry) and Shortcuts (editable keymap, Hold to talk). Appearance (System, Light, Dark, Increase contrast) is in the sidebar project menu, not a Settings page. About is its own window from the app menu. Away mode is controlled from the sidebar; available return briefings can be reopened there. Not built: Models per seat type, Idle shutdown. Providers shows OpenAI and Anthropic connection state, loading and errors; an expired access token alone does not establish that a renewable session has expired. When provider routes are unavailable, Settings offers Reconnect until they load. | Sign in or out through existing provider flows, retry a failed lookup or Runtime connection, edit settings in place | [replit-settings-02](references/replit-settings-02.jpg), [replit-settings-05](references/replit-settings-05.jpg), [replit-settings-15](references/replit-settings-15.jpg), [gumloop-settings](references/gumloop-settings.jpg) and the other Replit settings frames |
| Palette and menus | "Find a command from the keyboard" | Cmd-K searches app actions and available project commands and skills, with source and description. Selecting a command opens New work; skipped definitions have diagnostics. A no-match query keeps the search text, explains that there are no matches and offers keyboard guidance without a selectable result. Slash suggestions in the Hull composer are project-scoped. See [Slice 01 progress](../../missions/hull-v2/slices/01-skills-and-commands/PROGRESS.md) for acceptance status. Native menus expose supported actions. | Cmd-K; Up/Down or Ctrl-P/Ctrl-N to move; Enter to select; Escape dismisses suggestions without losing the draft | Standard macOS menus and Cmd-K palette; [searchable-agent-home](references/searchable-agent-home.jpg) for search and [replit-home-composer](references/replit-home-composer.jpg) for composer context. |

**Oversight:** Project home leads with active work and Needs you; Inbox keeps its question list and detail; the sidebar shows one project-level needs-you count and opens missions or seats without repeating question rows or nested waiting badges. A seat's saved plan and tool rows stay in its chat, with loading, error and unknown status shown honestly. See [Project home](screens/project-home.md), [Sidebar](screens/sidebar.md) and [Seat view](screens/seat-view.md).

## Project home layout

This is the current layout. Seats stay in the sidebar; plans stay with their seat or work detail.

Single column, max width 880 px, centered in the main area, 24 px side padding. This is a project overview body without a right rail, because progress charts and activity feeds do not answer "what's stuck". The page scrolls as one, with no nested scroll areas.

1. **Header.** Row 1: the project name (title size, inline rename on double-click), then on the right the New work button (primary, Cmd-N). Row 2, a property line in muted text: the folder path (click opens Finder), "N seats", and the cost to date. Cost comes from summing `SeatView.usage.costs` per currency. When any seat's `cost_coverage` is Partial, show "at least $X". When it is Unknown, show "Cost unknown". Never show $0 for unknown. With more than one currency, list each.
2. **Active work.** One row per mission or ad-hoc thread: status mark, title, one-line state ("Running, seat Builder", "Blocked on you", "Failed: tests"), and on the right the seats working it. Up to 8 rows, then "Show all N". It leads the page, as the Project home row above describes.
3. **Needs you.** Rows match the Inbox rows: who asks, what's blocked, and the waiting time in words. Enter opens the question in the Inbox. Hidden when empty. Supporting context under Active work. Row height is `PROJECT_HOME_DECISION_ROW_HEIGHT` (52 px), not the Inbox list row.
4. **Seat and plan access.** Keep seats in the sidebar and plans in their relevant seat or work detail. Do not repeat them as separate lists on Project home.
5. **Routines.** Name, schedule in words, and next run. Hidden when there are no routines. No placeholder card.

Section headers use small-caps muted labels with a count, the same as the sidebar. 32 px between sections, 36 px rows, with the hover state from kit `ListItem`.

States: loading shows skeleton rows in each section, with the header name real and the counts as skeletons. Error shows an inline "Couldn't load this project" with Retry, in place of the sections, and the header stays. A project with no seats and no work shows a single empty line, "Nothing running here yet", and New work stays in the header. Agents add the seats the work needs. Partial data renders what is known and marks unknown counts as loading, never as 0.

Data: the header and cost come from `seat_view_snapshot`; seat access remains in the sidebar. Needs you comes from the Inbox load filtered by project. Runtime's `project_mission_snapshot` projects the mission/slice tree and its needs-you counts; it is not an Active work projection. Hide unavailable sections rather than inventing their contents.

Keyboard: J and K move across all rows in page order, Enter opens, Cmd-N opens New work for this project, Escape returns focus to the sidebar.

## Conversational voice (future, not in current delivery)

Conversational voice is intended as a mode of the same Hull conversation, not a new agent. The transcript remains the record, with clear listening, thinking and speaking states and visible stop and mute controls. It needs its own screen spec before implementation. The current Hull chat has no microphone control.

## Cut

- Pods as the top level of the sidebar. Pods sit inside a project, under it.
- Seat names shown alone. The current task leads, the name is secondary.
- Bare ages ("3h"). Show the state in words, for example "Waiting on you 3h".
- "held". Say "2 messages waiting".
- Fixture seats in any real build.
- The Inbox without a count.
- Duplicate Needs you lists and waiting-count badges below the project row. Questions remain in Inbox and Project Home; the project row keeps the one rolled-up count.

## References

[references/README.md](references/README.md) is the only UI reference set. The older Linear, Zed and Cursor shots and the per-screen Mobbin collections are retired.

## Data gaps (from design.architect)

Runtime exposes a project mission/slice tree. Adapters must preserve those identities and project scope rather than reconstructing ancestry from labels. An unresolved count shows as loading, never as 0.

## Build order

The first pass (sidebar, Inbox, project home, New work, Routines) has shipped. Fixes to existing screens are the "Screen fixes" list in `missions/hull-v1/PROGRESS.md`, worst screen first, run alongside feature slices.
