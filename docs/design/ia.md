# Hull app map

Owner: design.designer. Source: GOAL.md and Tayo's direction of 2026-10-23. Reference screenshots sit in `docs/design/ia/`, one per screen. They are the mockups. Every UI PR names the job below that it serves.

**Whole screen first.** Before an implementer starts a new screen or a major change to one, the designer posts a one-page spec in `docs/design/screens/` as part of that slice. It covers the job, the one primary action, what is secondary or hidden, the type scale, the states, and a side-by-side crop against the closest reference. Specs build from the [shared patterns](patterns.md). At each slice acceptance, the designer runs one full-screen pass against the reference for every screen the slice touched and adds what it finds to the fix list in `missions/hull-v1/PROGRESS.md`. This is part of acceptance, not an extra gate.

Specs: [Seat view](screens/seat-view.md), [Sidebar](screens/sidebar.md), [Hull](screens/hull.md).

## Structure

The sidebar holds the app-wide **Hull** conversation first, then Inbox, then **projects** as a collapsible tree ([spec](screens/sidebar.md)): project, then Needs you, Missions (each mission expands to its slices), and Seats. Routines and **What Hull has learned** each have one app-level entry after the projects. Learned offers This project and Everywhere scopes and is disabled with a hover tooltip when no project is available. With multiple pods, group seats under their actual pod and include an explicit **Ungrouped** group for seats with no pod. With one pod or none, list seats flat. Pods are not a navigation level. Needs-you counts roll up to every level. Agents manage the team, so the tree only displays it. The one manual team control is changing a seat's provider and model. The main area shows whatever is selected. Seat rows say what the seat is doing (the current task title), with the role second. Never "impl-2" alone, never a bare age, never "held". When the task is unknown, the row says "No current task", never an invented one.

## Radius and row treatment

Use `CONTROL_RADIUS` (6 px) for controls and `SURFACE_RADIUS` (8 px) for grouped or floating surfaces. Pills remain fully rounded. Interactive rows fill the available width and keep square corners for selected, hover, and focus treatments. Do not add one-off pixel radii.

## Screens
| Screen | User job | What it shows | Key actions | Reference |
|---|---|---|---|---|
| Launch | "Pick up where I left off" | The last project open in the main area, with the sidebar. The Inbox count is visible. | Cmd-K, Cmd-N | Linear opens the last view. Zed restores the workspace. |
| Projects sidebar | "Go to any project and see what needs me" | See [the spec](screens/sidebar.md). Inbox with an unanswered count. Projects as a tree, each with a rolled-up needs-you count. Expanded: Needs you, Missions (slices inside), Seats (task title first, then role and status). With multiple pods, group seats under actual pod names and show an explicit Ungrouped group for seats without a pod; with one pod or none, keep seats flat. Active work belongs on Project home, not in the sidebar. Collapsed: the name plus its count. Footer: away switch and settings. | + New project. Enter opens. Rename inline by double-clicking the name or from the menu. Hover "..." menu: Rename, Archive (no confirm, Undo toast, "Archived" at the list end), Settings, Open in Finder. Drag to reorder, or Cmd-Opt-Up/Down. Empty sections are hidden. Each section shows at most 5 rows, then "Show all N" opens the project home. Arrow keys per the tree pattern (Right opens or enters, Left closes or goes to the parent). States: empty, loading (skeleton rows, not zero), error (inline retry). | Linear's sidebar (teams expand with a hover menu). Zed's threads sidebar (threads grouped by project, + on the header). Conductor (workspaces per repo). |
| Project home | "What is this project doing and what's stuck?" | **Target:** Header with the name, the cost to date, and New work. Lead with one Active work list rather than separate work, seat and plan lists. Needs you and Routines provide supporting context when available. Seats remain accessible in the sidebar and plans from the relevant seat or work detail. | New work, open an item or a seat from the sidebar | The Linear project overview. The Cursor Agents Window. |
| Seat view | "Watch a seat, take over, hand back" | See [the spec](screens/seat-view.md). One chat view, no tabs. Header with the task title, a status chip and Hand back when you have control. A collapsed plan strip, the chat, and a composer at the bottom. Typing in the composer takes control. Inbox answers to this seat queue while you have control. | Type to take control, Hand back (Cmd-Shift-T). Overflow: Copy seat ID. | Zed's agent panel thread ([crop](ia/seat-view-zed.webp)). OpenCode desktop chat. Claude Code. |
| Hull | "Talk to Hull without choosing a project" | Tayo's primary surface, the conversation he uses most. Separate from Inbox. Project leads can also be talked to directly, and a message sent in a seat's chat is seen by that seat. | Send, retain an unsent draft across restart, open from the sidebar without changing the selected project. Empty state: "Start a conversation with Hull." | Seat-view chat without seat chrome, Codex home chat entry and Linear Ask. |
| Inbox | "Answer what's blocking the team, fast" | A list grouped by project. Each row: who asks, what's blocked, the proposed answer. Detail: the question, context and source, the proposed answer, then Accept or edit. It keeps the draft and status for each question, and on an unknown commit it offers a Retry instead of claiming failure. Answered-for-you items show as Review. | Accept (Enter), Reject a proposal (X), Retry when available (R), Edit, Snooze (H), J and K to move, Cmd-I to open Inbox | Linear Inbox (Priority tab, J/K, snooze) |
| New work | "Give work to a project without ceremony" | A composer sheet: the project (defaults to the current one), a plain-text ask, ad-hoc or mission (ad-hoc is the default), seat or auto, model, and a "Run now" or "Schedule" toggle | Cmd-N, Cmd-Enter to start | Codex New chat composer. Cursor new-agent prompt. Zed's + on the project header. |
| Away briefing | "What happened while I was gone?" | When you're back: a short summary, decisions made for you and why (each one reviewable), what's still waiting, and what failed | Review a decision, undo where possible, open an item | The Linear Pulse digest. Codex's daily work brief. |
| Routines | "Run this every morning, or once on Friday" | A list for each project: name, schedule, the seats, last run, next run, and where the result lands (the Inbox or the briefing) | New routine, Run now, Pause, Edit | The Codex automations list. Cursor's /loop. |
| What Hull has learned | "Review what Hull has learned for this project" | One app-wide navigation entry opens Learned with This project and Everywhere scopes. Load additional evidence on demand; preserve the existing entries and offer Retry if loading fails. When there is no project, a hover tooltip explains why the entry is unavailable. | Inspect a belief and its evidence, load more, retry | The shared list and detail pattern. |
| Settings | "Set providers, models and autonomy" | Built: Providers (OpenAI and Anthropic sign-in, state, retry) and Shortcuts (editable keymap, Hold to talk). Appearance (System, Light, Dark, Increase contrast) is in the sidebar project menu, not a Settings page. About is its own window from the app menu. Not built: Models per seat type, Away mode and return briefing, Idle shutdown. Providers shows OpenAI and Anthropic connection state, loading and errors; an expired access token alone does not establish that a renewable session has expired. | Sign in or out through existing provider flows, retry a failed lookup, edit settings in place | The Zed settings editor. |
| Palette and menus | "Do anything from the keyboard" | Cmd-K palette with every action, each with a reason when it can't run. Native menus mirror it: File (New project, New work), View (Inbox, sidebar), Seat (Take control, Hand back). | Cmd-K; Up/Down or Ctrl-P/Ctrl-N to move through results; Enter to run; the menu bar | Zed's command palette. The Linear Cmd-K. |

## First run

Job: "Get to my first conversation in under a minute." One screen, shown only when no provider is signed in. Not a tour.

- **Layout:** centred card in the empty main area, sidebar hidden. Title "Welcome to Hull", one line: "Sign in to a model provider to get started."
- **Step 1, Sign in:** two rows, OpenAI and Anthropic, each with a Sign in button. It reuses the Settings Providers sign-in, state and retry, so there is one implementation. A signed-in row shows a check and the account.
- **Step 2, Model:** appears under the card once any provider is signed in. One picker, defaulting to the cheapest capable model of that provider. Choosing sets the default model for new seats. Hull does not ask about seat types or autonomy.
- **Continue:** enabled when a provider is signed in and a model is picked. It opens the project picker (open a folder, or New project), then the normal launch view. Enter continues.
- **Skip:** "Set up later" below the card opens the app. Sign-in failures show inline on the row with Retry and keep the card open.
- **Return:** Settings > Providers is the only place to change this afterwards. The screen never reappears while any provider is signed in, even after signing out of another.
- **Empty states:** with no provider, New work and the composer show "Sign in to send" and open this screen. No fake data.
- **Keep:** no account creation, no checklist, no tooltips tour, no telemetry prompt. Voice and shortcuts stay in Settings.
- **Reference:** Zed's welcome sign-in, Codex's first launch, Linear's workspace setup. Build: ui-impl-2, after its first-run PR.

## Project home layout

This is the current layout. Seats stay in the sidebar; plans stay with their seat or work detail.

Single column, max width 880 px, centered in the main area, 24 px side padding. This is Linear's overview body without its right rail, because progress charts and activity feeds do not answer "what's stuck". The page scrolls as one, with no nested scroll areas.

1. **Header.** Row 1: the project name (title size, inline rename on double-click), then on the right the New work button (primary, Cmd-N). Row 2, a property line in muted text: the folder path (click opens Finder), "N seats", and the cost to date. Cost comes from summing `SeatView.usage.costs` per currency. When any seat's `cost_coverage` is Partial, show "at least $X". When it is Unknown, show "Cost unknown". Never show $0 for unknown. With more than one currency, list each.
2. **Needs you.** Rows match the Inbox rows: who asks, what's blocked, the proposed answer, and the waiting time in words. Enter opens the question in the Inbox. Hidden when empty.
3. **Active work.** One row per mission or ad-hoc thread: status mark, title, one-line state ("Running, seat Builder", "Blocked on you", "Failed: tests"), and on the right the seats working it. Up to 8 rows, then "Show all N".
4. **Seat and plan access.** Keep seats in the sidebar and plans in their relevant seat or work detail. Do not repeat them as separate lists on Project home.
5. **Recently done.** A plain list of the last 5 accepted work items: title, outcome and when accepted; click opens the detail. Hidden when empty. No filters, no collapse.
6. **Routines.** Name, schedule in words, and next run. Hidden when there are no routines. No placeholder card.

Section headers use small-caps muted labels with a count, the same as the sidebar. 32 px between sections, 36 px rows, with the hover state from kit `ListItem`.

States: loading shows skeleton rows in each section, with the header name real and the counts as skeletons. Error shows an inline "Couldn't load this project" with Retry, in place of the sections, and the header stays. A project with no seats and no work shows a single empty block, "Nothing running here yet", with New work. Agents add the seats the work needs. Partial data renders what is known and marks unknown counts as loading, never as 0.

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
- Attention states hidden inside collapsed pods or missions. Every level shows its rolled-up count.

## Reference shots

All are in-app screenshots, not docs pages. Mobbin shots are public curated captures. Broader screen sets are in the [Mobbin reference collections](mobbin-references.md), organized by screen type. Those private collections keep their screenshots on Mobbin.

- [sidebar.png](ia/sidebar.png): Linear. Teams expand like a dropdown into their contents. Hull projects copy this, with Needs you, Missions and Seats as children. Seats group under actual pod names only when multiple pods exist; unassigned seats appear under Ungrouped. See the [annotated Slice 04 target](ia/projects-first-sidebar-reorder.svg).
- [inbox.png](ia/inbox.png): Linear Inbox. Count in the sidebar, list and detail side by side, title plus a one-line reason plus age on each row.
- [project-home.png](ia/project-home.png): Linear project overview. Header properties, latest update, progress and activity.
- [seat-view-zed.webp](ia/seat-view-zed.webp): Zed agent panel thread, cropped from the review poster on zed.dev/agentic, with numbered notes. A one-row header, the reply as plain text, code in bordered blocks, a compact edits bar and the composer pinned to the bottom.
- [new-work.png](ia/new-work.png): Cursor agents. The composer sits on top, then recent agents with status, model and repo. The sidebar has New Agent and Automations.

## Data gaps (from design.architect)

Runtime exposes a project mission/slice tree. Adapters must preserve those identities and project scope rather than reconstructing ancestry from labels. An unresolved count shows as loading, never as 0.

## Build order

The first pass (sidebar, Inbox, project home, New work, Routines) has shipped. Fixes to existing screens are the "Screen fixes" list in `missions/hull-v1/PROGRESS.md`, worst screen first, run alongside feature slices.
