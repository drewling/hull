# Hull app map

Owner: design.designer. Source: GOAL.md and Tayo's direction of 2026-10-23. Reference screenshots sit in `docs/design/ia/`, one per screen. They are the mockups. Every UI PR names the job below that it serves. Any new screen needs a 1-page shape (job, entry point, content, states, reference) approved by the designer before code.

## Structure

The sidebar holds Inbox at the top, then **projects**. Pods are not a nav level. A project expands to show what needs you, active work and seats. The main area shows whatever is selected. Seat rows say what the seat is doing (the current task title), with the role second. Never "impl-2" alone, never a bare age, never "held". When the task is unknown, the row says "No current task", never an invented one.

## Screens

| Screen | User job | What it shows | Key actions | Reference |
|---|---|---|---|---|
| Launch | "Pick up where I left off" | The last project open in the main area, with the sidebar. The Inbox count is visible. With no projects, Onboarding. | Cmd-K, Cmd-N | Linear opens the last view. Zed restores the workspace. |
| Projects sidebar | "Go to any project and see what needs me" | Inbox with an unanswered count. Projects, each with a needs-you count. Expanded: Needs you (the questions), Active work (missions and ad-hoc threads, each with a status mark and a one-line state), Seats (task title, role, status). Collapsed: the name plus its count. Footer: away switch and settings. | + New project. Enter opens. Rename inline by double-clicking the name or from the menu. Hover "..." menu: Rename, Archive (no confirm, Undo toast, "Archived" at the list end), Settings, Open in Finder. Drag to reorder, or Cmd-Opt-Up/Down. Empty sections are hidden. Each section shows at most 5 rows, then "Show all N" opens the project home. Arrow keys, Left and Right to collapse and expand. States: empty, loading (skeleton rows, not zero), error (inline retry). | Linear's sidebar (teams expand with a hover menu). Zed's threads sidebar (threads grouped by project, + on the header). Conductor (workspaces per repo). |
| Project home | "What is this project doing and what's stuck?" | Header with the name, the cost to date, and New work. Sections: Needs you, Active work, Recently done, Routines. Seats in a compact strip. | New work, open an item, take over a seat | The Linear project overview. The Cursor Agents Window. |
| Seat view | "Watch a seat, take over, hand back" | Header: task title, role, project, model, status, cost. Tabs: Transcript, Terminal. Control bar: Observing, then "Taking control..." (pending, the seat has not stopped yet), then "You have control" (acquired), plus the typing guard state. Inbox answers to this seat queue while you have control. | Take control (Cmd-Shift-T), Hand back, Pause delivery, Open task | Zed's agent panel thread. Conductor's workspace chat with a terminal. |
| Inbox | "Answer what's blocking the team, fast" | A list grouped by project. Each row: who asks, what's blocked, the proposed answer. Detail: the question, context and source, the proposed answer, then Accept or edit. It keeps the draft and status for each question, and on an unknown commit it offers a Retry instead of claiming failure. Answered-for-you items show as Review. | Accept (Enter), Edit, Snooze, J and K to move, G then I to open | Linear Inbox (Priority tab, J/K, snooze) |
| New work | "Give work to a project without ceremony" | A composer sheet: the project (defaults to the current one), a plain-text ask, ad-hoc or mission (ad-hoc is the default), seat or auto, model, and a "Run now" or "Schedule" toggle | Cmd-N, Cmd-Enter to start | Codex New chat composer. Cursor new-agent prompt. Zed's + on the project header. |
| Away briefing | "What happened while I was gone?" | When you're back: a short summary, decisions made for you and why (each one reviewable), what's still waiting, and what failed | Review a decision, undo where possible, open an item | The Linear Pulse digest. Codex's daily work brief. |
| Routines | "Run this every morning, or once on Friday" | A list for each project: name, schedule, the seats, last run, next run, and where the result lands (the Inbox or the briefing) | New routine, Run now, Pause, Edit | The Codex automations list. Cursor's /loop. |
| Settings | "Set providers, models, away rules" | Sections: Providers and fallback, Models per seat type, Away mode never-list, Idle shutdown, Appearance, Shortcuts | Edit in place, with no Save button | The Zed settings editor. |
| Onboarding | "Get from nothing to a running team" | Add a project (folder picker), then pick or generate seats, then connect a provider, then first work. Each step can be skipped. | Add project, Skip | The Conductor add-repository flow. The Zed welcome screen. |
| Palette and menus | "Do anything from the keyboard" | Cmd-K palette with every action, each with a reason when it can't run. Native menus mirror it: File (New project, New work), View (Inbox, sidebar), Seat (Take control, Hand back). | Cmd-K, the menu bar | Zed's command palette. The Linear Cmd-K. |

## Cut

- Pods as the top level of the sidebar. Pods become a filter or a small label on seats.
- Seat names shown alone. The current task leads, the name is secondary.
- Bare ages ("3h"). Show the state in words, for example "Waiting on you 3h".
- "held". Say "2 messages waiting".
- Fixture seats in any real build.
- The Inbox without a count.
- Attention states hidden inside pods. Needs you sits at the top of each project and the counts roll up.

## Reference shots

All are in-app screenshots, not docs pages. Mobbin shots are public curated captures.

- [sidebar.png](ia/sidebar.png): Linear. Teams expand like a dropdown into their contents. Hull projects copy this, with Needs you, Active work and Seats as the children.
- [inbox.png](ia/inbox.png): Linear Inbox. Count in the sidebar, list and detail side by side, title plus a one-line reason plus age on each row.
- [project-home.png](ia/project-home.png): Linear project overview. Header properties, latest update, progress and activity.
- [new-work.png](ia/new-work.png): Cursor agents. The composer sits on top, then recent agents with status, model and repo. The sidebar has New Agent and Automations.

## Data gaps (from design.architect)

These rows need adapter plumbing before ui-impl can show them.

- Task title: `core::SeatView.current_task` has it, but `AppSeat::from_runtime` drops it.
- Mission ancestry: `scope::TaskContext` holds it, but nothing projects it yet.
- Counts by project: these need a project id on each item, plus loading and unknown states. An unresolved count shows as loading, never as 0.

## Build order

1. Projects sidebar with real task-title rows (ui-impl, starts 21:40Z)
2. Inbox count and grouping
3. Project home
4. New work
5. Briefing and routines, once their slices land
