# Hull app map

Owner: design.designer. Source: GOAL.md and Tayo's direction of 2026-10-23. Reference screenshots sit in `docs/design/ia/`, one per screen. They are the mockups. Every UI PR names the job below that it serves.

**Whole screen first.** Before an implementer starts a new screen or a major change to one, the designer posts a one-page spec in `docs/design/screens/` as part of that slice. It covers the job, the one primary action, what is secondary or hidden, the type scale, the states, and a side-by-side crop against the closest reference. Specs build from the [shared patterns](patterns.md). At each slice acceptance, the designer runs one full-screen pass against the reference for every screen the slice touched and adds what it finds to the fix list in `missions/hull-v1/PROGRESS.md`. This is part of acceptance, not an extra gate.

Specs: [Seat view](screens/seat-view.md), [Sidebar](screens/sidebar.md), [Hull](screens/hull.md), [Onboarding](screens/onboarding.md).

## Structure

The sidebar holds the app-wide **Hull** conversation first, then Inbox, then **projects** as a collapsible tree ([spec](screens/sidebar.md)): project, then Needs you, Missions (each mission expands to its slices), and Seats. With multiple pods, group seats under their actual pod and include an explicit **Ungrouped** group for seats with no pod. With one pod or none, list seats flat. Pods are not a navigation level. Needs-you counts roll up to every level. Agents manage the team, so the tree only displays it. The one manual team control is changing a seat's provider and model. The main area shows whatever is selected. Seat rows say what the seat is doing (the current task title), with the role second. Never "impl-2" alone, never a bare age, never "held". When the task is unknown, the row says "No current task", never an invented one.

## Radius and row treatment

Use `CONTROL_RADIUS` (6 px) for controls and `SURFACE_RADIUS` (8 px) for grouped or floating surfaces. Pills remain fully rounded. Interactive rows fill the available width and keep square corners for selected, hover, and focus treatments. Do not add one-off pixel radii.

## Screens
| Screen | User job | What it shows | Key actions | Reference |
|---|---|---|---|---|
| Launch | "Pick up where I left off" | The last project open in the main area, with the sidebar. The Inbox count is visible. With no projects, Onboarding. | Cmd-K, Cmd-N | Linear opens the last view. Zed restores the workspace. |
| Projects sidebar | "Go to any project and see what needs me" | See [the spec](screens/sidebar.md). Inbox with an unanswered count. Projects as a tree, each with a rolled-up needs-you count. Expanded: Needs you, Missions (slices inside), Seats (task title first, then role and status). With multiple pods, group seats under actual pod names and show an explicit Ungrouped group for seats without a pod; with one pod or none, keep seats flat. Active work belongs on Project home, not in the sidebar. Collapsed: the name plus its count. Footer: away switch and settings. | + New project. Enter opens. Rename inline by double-clicking the name or from the menu. Hover "..." menu: Rename, Archive (no confirm, Undo toast, "Archived" at the list end), Settings, Open in Finder. Drag to reorder, or Cmd-Opt-Up/Down. Empty sections are hidden. Each section shows at most 5 rows, then "Show all N" opens the project home. Arrow keys per the tree pattern (Right opens or enters, Left closes or goes to the parent). States: empty, loading (skeleton rows, not zero), error (inline retry). | Linear's sidebar (teams expand with a hover menu). Zed's threads sidebar (threads grouped by project, + on the header). Conductor (workspaces per repo). |
| Project home | "What is this project doing and what's stuck?" | Header with the name, the cost to date, and New work. Sections: Needs you, Active work, Recently done, Routines. Seats in a compact strip; only seats with saved plans add a plan summary below. | New work, open an item, take over a seat | The Linear project overview. The Cursor Agents Window. |
| Seat view | "Watch a seat, take over, hand back" | See [the spec](screens/seat-view.md). One chat view, no tabs. Header with the task title, a status chip and Hand back when you have control. A collapsed plan strip, the chat, and a composer at the bottom. Typing in the composer takes control. Inbox answers to this seat queue while you have control. | Type to take control, Hand back (Cmd-Shift-T). Overflow: Open task, Pause delivery, Undo file changes. | Zed's agent panel thread ([crop](ia/seat-view-zed.webp)). OpenCode desktop chat. Claude Code. |
| Hull | "Talk to Hull without choosing a project" | The primary chat. Hull delegates project work to seats and shows where it went. Separate from Inbox and project-local leads. The shipped first increment is chat only with no project access, tools or delegation yet, and its composer states, until delegation lands: "Chat only for now. Hull cannot delegate project work from this conversation yet." | Send, retain an unsent draft across restart, open from the sidebar without changing the selected project. Empty state: "Start a conversation with Hull." | Seat-view chat without seat chrome, Codex home chat entry and Linear Ask. |
| Inbox | "Answer what's blocking the team, fast" | A list grouped by project. Each row: who asks, what's blocked, the proposed answer. Detail: the question, context and source, the proposed answer, then Accept or edit. It keeps the draft and status for each question, and on an unknown commit it offers a Retry instead of claiming failure. Answered-for-you items show as Review. | Accept (Enter), Reject a proposal (X), Retry when available (R), Edit, Snooze (H), J and K to move, Cmd-I to open Inbox | Linear Inbox (Priority tab, J/K, snooze) |
| New work | "Give work to a project without ceremony" | A composer sheet: the project (defaults to the current one), a plain-text ask, ad-hoc or mission (ad-hoc is the default), seat or auto, model, and a "Run now" or "Schedule" toggle | Cmd-N, Cmd-Enter to start | Codex New chat composer. Cursor new-agent prompt. Zed's + on the project header. |
| Away briefing | "What happened while I was gone?" | When you're back: a short summary, decisions made for you and why (each one reviewable), what's still waiting, and what failed | Review a decision, undo where possible, open an item | The Linear Pulse digest. Codex's daily work brief. |
| Routines | "Run this every morning, or once on Friday" | A list for each project: name, schedule, the seats, last run, next run, and where the result lands (the Inbox or the briefing) | New routine, Run now, Pause, Edit | The Codex automations list. Cursor's /loop. |
| Settings | "Set providers, models and autonomy" | Sections: Providers and fallback, Models per seat type, Away mode and return briefing, Idle shutdown, Appearance, Shortcuts | Edit in place, with no Save button | The Zed settings editor. |
| Onboarding | "Get from nothing to a running team" | Three skippable steps on one page ([spec](screens/onboarding.md)): add a project (folder picker), connect a provider, send the team its first work through Hull. Seats are not a step, agents set up the seats the work needs. | Add project, Skip, Skip setup | The Conductor add-repository flow. The Zed welcome screen. |
| Palette and menus | "Do anything from the keyboard" | Cmd-K palette with every action, each with a reason when it can't run. Native menus mirror it: File (New project, New work), View (Inbox, sidebar), Seat (Take control, Hand back). | Cmd-K; Up/Down or Ctrl-P/Ctrl-N to move through results; Enter to run; the menu bar | Zed's command palette. The Linear Cmd-K. |

## Project home layout

Single column, max width 880 px, centered in the main area, 24 px side padding. This is Linear's overview body without its right rail, because progress charts and activity feeds do not answer "what's stuck". The page scrolls as one, with no nested scroll areas.

1. **Header.** Row 1: the project name (title size, inline rename on double-click), then on the right the New work button (primary, Cmd-N). Row 2, a property line in muted text: the folder path (click opens Finder), "N seats", and the cost to date. Cost comes from summing `SeatView.usage.costs` per currency. When any seat's `cost_coverage` is Partial, show "at least $X". When it is Unknown, show "Cost unknown". Never show $0 for unknown. With more than one currency, list each.
2. **Needs you.** Rows match the Inbox rows: who asks, what's blocked, the proposed answer, and the waiting time in words. Enter opens the question in the Inbox. Hidden when empty.
3. **Active work.** One row per mission or ad-hoc thread: status mark, title, one-line state ("Running, seat Builder", "Blocked on you", "Failed: tests"), and on the right the seats working it. Up to 8 rows, then "Show all N".
4. **Seats.** A compact strip of wrapping chips, each with a status dot, the current task title (truncated) and the role in muted text. Click opens the seat view. When the task is unknown it says "No current task". Shift-click or "Take over" in the chip menu takes control.
5. **Recently done.** The last 5 work items accepted by the user, each with its title, the authored outcome description that was accepted (not generated result text), and when it was accepted. This is a bounded accepted-work subset, not a full history of finished or closed work. Collapsed under a header by default when Needs you is non-empty.
6. **Routines.** Name, schedule in words, and next run. Hidden when there are no routines. No placeholder card.

Section headers use small-caps muted labels with a count, the same as the sidebar. 32 px between sections, 36 px rows, with the hover state from kit `ListItem`.

States: loading shows skeleton rows in each section, with the header name real and the counts as skeletons. Error shows an inline "Couldn't load this project" with Retry, in place of the sections, and the header stays. A project with no seats and no work shows a single empty block, "Nothing running here yet", with New work. Agents add the seats the work needs. Partial data renders what is known and marks unknown counts as loading, never as 0.

Data: the header, Seats and cost come from `seat_view_snapshot`. Needs you comes from the Inbox load filtered by project. Runtime's `project_mission_snapshot` projects the mission/slice tree and its needs-you counts; it is not an Active work or full Recently done projection. Active work still needs task/thread state. Runtime's bounded Recently done projection includes user-accepted work only, with its authored outcome description and acceptance time; it does not claim actual result text or include every terminal outcome. Hide unavailable sections rather than inventing their contents.

Keyboard: J and K move across all rows in page order, Enter opens, Cmd-N opens New work for this project, Escape returns focus to the sidebar.

## Conversational voice (future, not in current delivery)

Conversational voice is intended as a mode of the same Hull conversation, not a new agent. The transcript remains the record, with clear listening, thinking and speaking states and visible stop and mute controls. It needs its own screen spec before implementation. The current host-only chat has no microphone control.

## Cut

- Pods as the top level of the sidebar. Pods sit inside a project, under it.
- Seat names shown alone. The current task leads, the name is secondary.
- Bare ages ("3h"). Show the state in words, for example "Waiting on you 3h".
- "held". Say "2 messages waiting".
- Fixture seats in any real build.
- The Inbox without a count.
- Attention states hidden inside collapsed pods or missions. Every level shows its rolled-up count.

## Reference shots

All are in-app screenshots, not docs pages. Mobbin shots are public curated captures.

- [sidebar.png](ia/sidebar.png): Linear. Teams expand like a dropdown into their contents. Hull projects copy this, with Needs you, Missions and Seats as children. Seats group under actual pod names only when multiple pods exist; unassigned seats appear under Ungrouped. See the [annotated Slice 04 target](ia/projects-first-sidebar-reorder.svg).
- [inbox.png](ia/inbox.png): Linear Inbox. Count in the sidebar, list and detail side by side, title plus a one-line reason plus age on each row.
- [project-home.png](ia/project-home.png): Linear project overview. Header properties, latest update, progress and activity.
- [seat-view-zed.webp](ia/seat-view-zed.webp): Zed agent panel thread, cropped from the review poster on zed.dev/agentic, with numbered notes. A one-row header, the reply as plain text, code in bordered blocks, a compact edits bar and the composer pinned to the bottom.
- [new-work.png](ia/new-work.png): Cursor agents. The composer sits on top, then recent agents with status, model and repo. The sidebar has New Agent and Automations.

## Data gaps (from design.architect)

Runtime exposes a project mission/slice tree. Adapters must preserve those identities and project scope rather than reconstructing ancestry from labels. Active work and Recently done still need their own task/thread projection. An unresolved count shows as loading, never as 0.

## Build order

The first pass (sidebar, Inbox, project home, New work, Routines) has shipped. Fixes to existing screens are the "Screen fixes" list in `missions/hull-v1/PROGRESS.md`, worst screen first, run alongside feature slices.
