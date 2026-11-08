# Project home

User job: "What is this project doing and what's stuck?" Layout, section order and data sources are in [ia.md, Project home layout](../ia.md). This file is the build target for the Slice 11 fixes: row anatomy, the repeated-text rule, states and keyboard.

## Wording

Words for a person, never the scheduler's. Say what is happening to their work and what, if anything, they can do. No "wake", "admission", "recovery", "lease" or "obligation" on this screen.

| Today (code) | Say instead |
|---|---|
| "Wake admission paused" (status word) | "Paused" |
| "Recorded as running" (status word) | "Running" while confirmed. While only recorded: "Running (last seen {age} ago)". When the time is unknown: "Running (last seen time unavailable)", never an invented age. |
| "New scheduled wakes are paused while Hull retries startup recovery." | "Hull is getting this project ready. Scheduled work is paused while Hull retries." (no promise of when it resumes) |
| "New scheduled wakes are paused while this project is unavailable." | "This project is unavailable. Scheduled work is on hold." |
| "Project recovery is paused while Hull retries startup recovery." | "Hull is still getting this project ready." |
| "Could not finish recovery. Try again." | "Couldn't get this project ready. Try again." |
| "Seat activity is recorded. Live status is unconfirmed." | "Live status is unconfirmed." (once, per the header rule) |
| "1 seat recorded as running" | the seat name, per Seat identity |

Show at most one project-level notice line under the header, and drop it when the project is fine. The detailed reason stays in the tooltip of the status word, still in plain words.

## Needs you section

Open decisions for this project, newest first, as plain one-line-plus-meta rows like Inbox rows (question, then the asking seat and wait time). Each row opens that decision.

- **Preview.** Show 5 rows. The heading reads "Needs you · 5 of 11" when more exist, and "Needs you · 3" when all fit. The count always matches what the list can reach.
- **Show all.** A ghost text action ("Show all 11", `META_SIZE`, `accent` text, no fill, no border) right-aligned on the heading row, not a full-width button under the list. Enter or Space activates it. After it is used the list shows every row and the action reads "Show fewer".
- **More pages.** When the Store has a next page, the total is unknown, so never print one. The heading counts what is loaded: "Needs you · 5 of 20+" is wrong because 20 is not known, so it counts the rows on screen: "Needs you · 5 shown" in the preview, and "Needs you · {n} shown" with the real loaded count after expanding (never "5 loaded" when more are loaded). The action reads "Show all loaded" (accent ghost text, same place). It expands to every loaded row and then reads "Show fewer". A second ghost action "See all in Inbox" sits beside it and opens Inbox, where later pages load. Once every page is loaded the normal "N of total" and "Show all N" rules apply and "See all in Inbox" goes away.
- **Empty.** No section when there is nothing waiting. Never "Needs you · 0".

## Active work row

Two lines, `SPACING::MD` side padding, `SPACING::SM` vertical, 1 px `border` between rows. Full-row hover and selected fill from `theme.rs` apply only once the row can open work detail (see Opening a row).

1. **Line 1.** Status dot (8 px, `status_*` token) in a fixed 16 px slot, title at `BODY_SIZE` truncating, then the status word right-aligned at `META_SIZE` in a fixed-width column (width of the longest status label, "Waiting on you", so the right edges line up down the page). Status color only on the dot, the word stays `text_muted`, except Failed in `status_error`.
2. **Line 2.** Meta at `META_SIZE`, `text_muted`, `·` separated: scope, pending obligations, running seats. Align line 2 with the title, not the dot.

### One fact, said once

- A row never repeats a phrase. If scope is unavailable, unknown or unsupported, drop the scope segment and show nothing in its place. Only show "Scope unavailable" once, in the Active work section header as a muted note ("Some scopes unavailable"), when at least one row lacks it.
- Drop a segment with nothing to say: no "No pending questions", no "No running seats". Show "1 question", "2 questions" and the seat names only when present.
- Seat names in line 2 are de-duplicated by seat. One chip per seat, never "Builder, Builder". Two seats with the same role show the task or a number: "Builder 1, Builder 2".
- **Seat identity.** Line 2 names the seat that holds the work by its seat name ("Builder"), from the task assignment, so a person can tell who is on it without opening anything. When status is only recorded, not confirmed, the name stays and the status word on the right carries the caveat ("Running (last seen {age} ago)", see Wording). No assignment recorded: drop the segment. A count like "1 seat recorded as running" never stands in for a name.
- A row with no meta segments is a single-line row. No empty line 2.

### Opening a row

- **Target.** Activating an Active work row (click or Enter) opens that work's own detail, for mission, ad-hoc and unassigned tasks alike. It never opens an unrelated seat or mission.
- **Current limitation.** Work detail does not exist yet. Until it ships, rows are plain and inert: not selectable, no pointer cursor, no hover, press or selected fill, no Enter promise in any hint, and no note. Clicking or pressing Enter does nothing.
- When work detail ships, delete this limitation and turn on the row actions in the same PR.

## Header, sections, rest

As in ia.md. Section headers are small-caps muted with a count, 32 px between sections. The page is one scroll, max width 880.

**Header property line.** Folder, then the seat count, then cost, in that order, separated like today. The seat count is always "N seats" ("1 seat"), from the roster, so it never depends on live status. Live status is separate: when it is confirmed, add "{w} working, {i} idle" after the count. When it is not confirmed, add nothing to this line, and show the one note "Live status is unconfirmed." as a muted line under it, only once. Never replace the count with a status sentence, and never print two sentences about the same fact (not "Seat activity is recorded. Live status is unconfirmed." plus a second notice).

**Seat counts that do not add up.** The roster count is the truth for "N seats". Working and idle are shown only for seats whose status is known. When working plus idle is less than N, add the remainder as "{k} status unknown" (muted, same line), so "5 seats · 0 working · 4 idle · 1 status unknown". Never fold the remainder into idle, and never print a count of working or idle that is not confirmed. With no status known at all, use the single "Live status is unconfirmed." note instead.

**Hierarchy between sections.** Both sections use the same bordered `raised` container, rows and hairlines, so the page reads as one structure. Active work comes first and Needs you second, and order plus the section heading carry the difference. Needs you is actionable at rest: each row ends with a visible ghost "Answer" text action (`META_SIZE`, `accent`, no fill or border) and the whole row still opens the decision, so the action is a label for the row, not a second target. Active work rows stay inert (see Opening a row) and show no action. A decision is shown once on screen: while Project home is open, the sidebar's Needs you row for this project stays collapsed by default (its count stays, and the user can still expand it). Project home remains the place that previews and opens the questions. This default applies only while Project home is open for that project, no other screen changes.

**Fixtures and seed states.** "Pending" on every row and "Some scopes unavailable" are correct for a seed where nothing has started and scopes are unreadable, they are not a data-wide rule. The evidence fixture must show mixed statuses (running, waiting, failed) and at least one row with a scope, per Evidence, so a scorer can judge "what is stuck". Change the fixture, not the screen.

## Mission and slice view

Opened from a mission or slice row. It replaces the line "Scoped work items and decision details are not available yet." and keeps what is above it: Back to project, the title, "{n} waiting on you", the mission usage line, and for a mission its slices.

- **Order.** Needs you first, then Active work, the same order as the project page. Both are filtered to this scope from the reads Project Home already loads. A mission includes its slices' work and decisions, and a slice only its own.
- **Rows.** The same Needs you row (question, asking seat and wait time, ghost "Answer") and the same Active work row as above. No new row type. A Needs you row opens its decision. Active work rows stay inert until work detail ships, like the project page.
- **Headings.** "Needs you · {n}" and "Active work · {n}", counts that match the rows. Each section uses the same preview and "Show all" rule as the project page. The count in the title line and the Needs you heading must agree.
- **Empty.** Skip a section with nothing in it. When both are empty, one muted line: "Nothing running here yet." Never "Needs you · 0".
- **Loading.** The title and Back stay, with skeleton rows in each section. **Failure.** "Couldn't load this mission" with a ghost small Retry, the same line inside a section if only that section failed. Keep the existing "This mission or slice is no longer available." when it was removed.
- **Keyboard.** Back to project is the first Tab stop. J and K, Enter and Esc work as on the project page.

## Mobbin reference

[Asana Web Screen](https://mobbin.com/screens/408774eb-3721-4758-8ae6-43add0febad9) shows a project overview with persistent project navigation, a title and status, project tabs, resource and milestone areas, and a separate activity timeline. Study how project identity and supporting context are grouped. Hull should keep its one-scroll, 880 px layout centered on active work and what is stuck. Do not copy Asana's portfolio and resource density or its activity-feed emphasis.

## States

- **Loading.** Real header name, skeleton rows per section with skeleton counts.
- **Error.** "Couldn't load this project" with a ghost small Retry in place of the sections, header stays. Per-section failure shows the same line inside that section only.
- **Empty.** "Nothing running here yet" under Active work, no other sections. New work stays in the header only. A project with no work and no recorded cost reads "No cost yet" in the header, not "Cost unknown", which is for a failed or missing cost read. The working dot is muted when the count is 0 and takes the running colour only above 0.
- **Partial or unknown.** Render what is known. Unknown cost reads "Cost unknown", never $0. Unknown is a muted note once per section, not per row.
- **Long and many.** Long titles truncate with a tooltip of the full text. Active work shows 8 rows then "Show all N".

## Keyboard

J and K move through the selectable rows in page order (Needs you and others, not Active work until work detail exists), Enter opens the selected row, Cmd-N New work, Esc returns to the sidebar.

## Evidence

Window-only light and dark frames from the shared dev build: populated with mixed statuses (running, waiting, failed), a row with unavailable scope, two seats sharing a role, long titles, and the loading, error and empty states. Stills do not show hover or keyboard focus, so include one frame with focus on a row.

Code: `crates/app/src/shell/project_home_rendering.rs`, `project_active_work_rendering.rs`.
