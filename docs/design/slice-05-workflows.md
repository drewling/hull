# Slice 05 workflows design brief (W4)

Owner: design.designer. Date: 2026-10-23. Status: proposed for lead acceptance. ui.impl builds W5a, W5b and W5c from it.

Authority:
- The [slice 05 plan](../../missions/hull-v1/slices/05-doing-the-work/PLAN.md) and the W0 entries in [DECISIONS.md](../../DECISIONS.md) own behavior. [GOAL](../../GOAL.md) is product authority.
- The accepted [workbench brief](slice-04-workbench.md) (U2a), the [palette brief](slice-04-palette.md) (U3) and polish waves [1](polish-wave1-titlebar.md) to [4](polish-wave4-roster.md) are the visual authority. Every color, type size and radius here is a token name from U2a. The only new values are the four layout values in section 7 and the work vocabulary in 3.1.
- The [slice 06 brief](slice-06-user-model.md) (M4) extends the inbox detail with confidence words and the Answered for you filter. This brief leaves room for both and draws neither.
- Native grades go in `missions/hull-v1/slices/05-doing-the-work/proof/visual-review.md`.

## 1. Design read

Slice 05 adds three jobs to the workbench: hand a seat some work, answer what the team is stuck on, and set work to run later. The bar is the same as slice 04: quiet, dense, keyboard-first. One more rule matters most here. **Nothing on screen claims more than the store knows.** A recorded answer is not a delivered answer, and a delivered answer is not finished work. A finished task is not accepted until you accept it. Each of those states gets its own words.

The three things to read in under a second, after the slice 04 three:
1. how many decisions are waiting on me
2. what a waiting decision blocks
3. whether my answer actually reached the seat

## 2. Navigation

Three destinations: **Inbox**, **Work** and **Seats**. Routines live inside Work. Everything is also reachable from the palette (section 8).

```text
+------------------+--------------------------------------------------------+
| (lights) Hull v  |  title row, 38 pt (wave 1)                             |
|------------------|--------------------------------------------------------|
| [inbox] Inbox  3 |  main region: the selected destination                 |
| [list]  Work     |                                                        |
|                  |                                                        |
| Seats            |                                                        |
|  main            |                                                        |
|   ● lead         |                                                        |
|  design          |                                                        |
|   ◐ designer  Waiting                                                     |
+------------------+--------------------------------------------------------+
```

- **Sidebar.** Two destination rows sit directly under the title row, above the roster: Inbox (Lucide `inbox`) and Work (Lucide `list-todo`). They are wave 4 one-line rows: 29 pt, 2 pt gap, 16 pt icon slot in `text_muted`, label `type_body`. Then 8 pt of space, then the existing roster under a "Seats" group label (`type_label`, `text_muted`). Seats is not its own row. Selecting a seat is how you go to Seats.
- **Inbox count.** The Inbox row's right slot shows the Waiting on you count in `type_meta` `text_muted`, tabular. It is hidden at 0. It is the same number as the Dock badge (section 6.4).
- **One sidebar selection.** Exactly one of Inbox, Work or a seat is selected (`selected` fill, weight 600). Up and Down in the sidebar move through the destination rows and the seat rows as one list. Return opens the selection in the main region and moves focus there, like a seat today.
- **Rail, below 960 pt.** The rail gets the two destination icons as its first rows under the title row, at the same 29 pt pitch, then the status glyphs. When Waiting on you is above 0, the Inbox icon gets a 6 pt filled dot at its top right in `status_waiting`. The count is in the tooltip and accessibility label ("Inbox, 3 waiting on you"), so the dot is never the only signal.
- **Project scope.** Inbox is app-wide (all authorized projects). Work is the current project. The sidebar project switcher changes Work and the roster, not the inbox. The inbox has its own project filter (section 4.1).
- **Title row.** The detail half of the title row (wave 1) shows the destination name in `type_title` when Inbox or Work is selected, at the same inset as the seat title.

## 3. Work

Work is a list-to-detail destination for the current project, with two tabs under the title row: **Tasks** and **Routines**. The tab strip is the slice 04 strip (32 pt, `surface`, active tab `selected`). Cmd-1 and Cmd-2 switch them when Work has focus, as for Transcript and Terminal.

### 3.1 Work vocabulary

Seat words (Running, Waiting, Idle, Failed, Stale, You) stay for seats. Tasks get their own short set, because a task is not a seat. These words are the only ones used for tasks in rows, detail, tooltips and accessibility labels.

| Task state | Word | Glyph (U2a 3.4 SVGs) | Row shows the word |
| --- | --- | --- | --- |
| Created or delivered, not yet started | Queued | idle (hollow, `text_faint`) | no |
| Claimed and running | Running | running | no |
| Waiting on a decision | Blocked | waiting | yes |
| Finished with evidence, waiting for you | Needs review | waiting | yes |
| Failed, or effect uncertain | Failed | failed | yes |
| Accepted by you | Accepted | Lucide `circle-check`, `text_faint` | no |
| No owner (target removed or invalid) | Unassigned | stale | yes |

"Needs review" and "Blocked" share the waiting glyph. The row word tells them apart, so the glyph is never the only signal (C10).

### 3.2 Task list

Grouped by state, in this order: Needs review, Blocked, Failed, Unassigned, Running, Queued, Accepted. Group headers are wave 4 headers (29 pt, `type_label`, count, disclosure chevron). Accepted starts collapsed. Empty groups are hidden. Within a group, oldest first, with task ID as the tie-break, so rows never jump.

Row, one line, wave 4 geometry:

```text
[glyph] Outcome text, truncates at the end      lead · hull-v1/05     Needs review
[glyph] Fix the reaper drain                    core · impl                    2m
```

- Left: glyph, then the task outcome in `type_body`.
- Middle: the assigned seat ("{pod} · {name}", or the name for Ungrouped) and, only if set, the mission and slice ("hull-v1/05") in `type_meta` `text_muted`. This truncates first.
- Right slot, one item: the state word for rows that show one (3.1), otherwise the age since the last state change in `text_faint`.
- Tooltip and accessibility label: "{outcome}, {state}, assigned to {seat}, {scope}, {age}".
- Lists are virtualized, and selection follows the task ID.

### 3.3 Task detail

Opens to the right of the list (section 7 for widths), or replaces it below the split width with a Back button.

- **Header.** Outcome in `type_title`, wrapping to at most 3 lines, then a meta line in `type_meta` `text_muted`: "Hull · hull-v1 / 05-doing-the-work · assigned to core · impl". A project-only task shows "Hull · no mission". The state word with its glyph sits on the right as a slice 04 status tag.
- **Done when.** The done condition, `type_body`, under a "Done when" `type_label`.
- **Timeline.** One line per observation, oldest first, `type_meta`: Created, Delivered to {seat}, Started, Blocked by a decision (a link to it), Handed off to {seat}, Finished, Accepted by you. Each has its time. A step that has not happened is not drawn. It is never drawn as greyed-out future steps, because that reads as a promise.
- **Evidence.** A list of result references (artifact name, seat, time), each opening its source. "No evidence attached" in `text_muted` when empty.
- **Actions,** right-aligned in a footer bar on `surface`, 40 pt, like the control bar:
  - **Accept** (primary, ⌘↵) only when the state is Needs review. Next to it, in `type_meta` `text_muted`: "Accepting confirms the result. It doesn't change anything outside Hull." Accept is never offered on Running, Queued or Blocked, and nothing a seat writes can show it as accepted.
  - **Open seat** goes to the assigned seat.
  - **Reassign…** opens the seat picker from 3.4. Unassigned tasks show it as the primary action.
- **Unassigned.** A line in `status_waiting` text with the stale glyph: "No seat owns this task: {reason}." Reasons: "the seat was removed", "the seat isn't in this project", "the seat no longer has access".

### 3.4 New work (composer)

⌘N, the palette action "New work…", or the plus button in the Work title row. A sheet built like the palette: `raised`, radius 10, 560 wide (`min(560, window width - 32)`), top at 18 percent, floating shadow, 12 pt content inset. Focus starts in Outcome.

```text
+--------------------------------------------------------+
| New work in Hull                                 [esc] |
|--------------------------------------------------------|
| Outcome                                                |
| [ Fix the reaper drain on shutdown                   ] |
| Done when                                              |
| [ The reaper test passes and no zombie remains       ] |
| [                                                    ] |
| [folder Hull] [user lead · main, project lead] [+ Mission or slice] |
|--------------------------------------------------------|
|                                   Cancel   Create ⌘↵   |
+--------------------------------------------------------+
```

- **Fields.** Outcome is one line. Done when is multi-line, 3 lines tall, then scrolls. Both are required. Inputs have a 1 px `border_strong` outline, radius 6, focus ring on focus.
- **Chips** (24 pt compact buttons, `hover` fill, radius 6, `type_meta`): Project, Assign to, and Mission or slice. Each opens a palette-style picker anchored to the chip, with type-to-filter.
  - **Project** shows the current project. It is required and always filled.
  - **Assign to** defaults to the project lead and says so: "lead · main, project lead". It never silently picks another seat. With no authorized lead, the chip reads "Choose a seat" in `status_waiting` text with the waiting glyph, and a line under the chips says "This project has no lead seat, so choose who does this." Create stays disabled until a seat is chosen. The picker lists only seats in this project that can take work.
  - **Mission or slice** is optional and collapsed by default ("+ Mission or slice"). The picker lists missions of this project, then their slices. Choosing a slice fills its mission.
- **Validation,** inline under the field, `type_meta` `status_error` with the failed glyph, shown on Create, never while typing:
  - "Add an outcome."
  - "Add a done condition."
  - "Slice {slice} belongs to {other project or mission}. Choose a slice in {mission}."
  - "{seat} isn't in this project."
- **Create** (⌘↵) records the task and closes the sheet. Focus goes to the new row in Work, Tasks. **Cancel** or Escape creates nothing and returns focus to where it was. If either field has text, Escape asks once: "Discard this work?" with Keep editing (default) and Discard.
- **Saving.** Create shows "Creating…" and is disabled until the store answers, so a held ⌘↵ creates one task. A failed save keeps the sheet open with "Couldn't create this work: {reason}. Nothing was saved."
- **IME.** Return during composition commits the composition only. ⌘↵ never fires during composition.

### 3.5 Routines

The Routines tab lists routines in the current project.

Row, one line:

```text
[repeat] Weekly dependency check     core · impl · Mon 09:00 Europe/London     in 3h
[repeat] Nightly footprint run       qa · Daily 02:00 America/New_York        Paused
```

- Icon Lucide `repeat` (recurring) or `calendar-clock` (one-off), `text_muted`.
- Middle, truncates first: target seat and the schedule in short form.
- Right slot, one item, in order: "Can't schedule" (resolution error, failed glyph left of the name), "Paused", "Running", otherwise the time to the next run ("in 3h", "tomorrow 09:00").
- Sort by next run, soonest first. Paused and errored routines sort last.

**Routine detail** has four parts, top to bottom:

1. **Summary.** Outcome in `type_title`. A plain sentence in `type_body`: "Every Monday at 09:00 in Europe/London, core · impl does this." Then "Next run: Mon 27 Oct, 09:00 GMT (UTC+0)".
2. **Awake notice,** directly under the next run, `type_meta` `text_muted`, with Lucide `clock`: "Runs only while Hull is running and this Mac is awake. Closing the window doesn't stop runs. Quitting Hull does. If runs are missed, Hull runs the latest one once when it can, within 24 hours, and records the rest as skipped." It is never hidden or dismissible (ADR0002, REVISIT in DECISIONS).
3. **Actions** in the detail footer bar: Run now (Lucide `play`), Pause or Resume (`pause`, `play`), Edit (`pencil`), Delete… (`trash`). Run now while a run is active says "A run is already going. Run another after it?" with Cancel (default) and Run after. Delete… confirms: "Delete {routine}? Future runs stop. Past runs and their results stay in history. A run already going is not stopped." Stopping a run in progress is a separate action on that occurrence ("Stop this run…"), never part of Pause or Delete.
4. **History,** newest first, one line per occurrence: scheduled time, then the result word, then a link to the task when one exists.

| Occurrence | Words |
| --- | --- |
| Pending | "Due {time}" |
| Running | "Running · started {time}" |
| Completed | "Done · {duration}" plus the result link |
| Failed | "Failed: {reason}" with reasons "seat not available", "not allowed", "sign-in needed", "not admitted", "result unknown, not retried", "run failed" |
| Held, human control | "Held: you had control of {seat}" |
| Held, previous run active | "Held: the previous run was still going" |
| Skipped, paused | "Skipped: paused" |
| Skipped, DST gap | "Skipped: {local time} didn't exist on {date} (clocks went forward)" |
| Skipped, catch-up | "Skipped: covered by the catch-up run" |
| Coalesced catch-up | "Caught up once for {n} missed runs, {first} to {last}" |
| Run now | "Run now · {time}" before the result words |
| Resolution error | "Couldn't work out the time: {reason}. Nothing ran." in `status_error` with the failed glyph |

Edited routines keep old history rows as they were. A row from an older revision shows "earlier version" in `text_faint`.

### 3.6 Routine editor

A sheet like the composer, titled "New routine" or "Edit routine". Fields in Tab order:

1. Outcome and Done when, as in 3.4.
2. **Run as**: the seat picker. Required, no default other than the project lead, same no-lead rule as 3.4.
3. **Repeat**: a three-way segmented control, Once, Daily, Weekly. Weekly shows seven weekday toggles (M T W T F S S, each 28 pt, labelled in full for VoiceOver), at least one required.
4. **Time** (24-hour, matches the macOS locale setting for 12-hour) and, for Once, **Date**.
5. **Time zone**: a searchable picker of IANA names with their current offset ("Europe/London, UTC+1"). Defaults to the Mac's zone, written out by name. Once has no zone field. It stores an instant, and the field shows it in the Mac's zone.
6. Mission or slice, optional, as in 3.4.

**Preview,** live under the fields, `type_meta`: the plain sentence from 3.5, then the next three runs with date, time and offset. Then the awake notice, adjacent to the preview, always. Then any of these, each on its own line:
- Fold: "Clocks go back on Sun 26 Oct. {time} happens twice that day, and the routine runs once, at the first one (UTC+1)."
- Gap: "Clocks go forward on Sun 29 Mar. {time} doesn't exist that day, so that run is skipped."
- One-off in the past: "That time has passed." with two buttons, Run now and Pick a later time. Save stays disabled until one is chosen.
- One-off on a repeated time: "{time} happens twice on {date}. Pick the first or the second." with two buttons. Save stays disabled until one is chosen.

**Errors,** inline, `status_error`, block Save: "Choose a time zone." "Hull doesn't know the time zone {name}." "Time zone data isn't available. Try again after updating Hull." "Pick at least one day." "{time} isn't a valid time."

Save (⌘↵) records a new revision. Cancel discards. The routine detail then shows the new next run.

## 4. Inbox

### 4.1 List

```text
+------------------------------------+-------------------------------------+
| Waiting on you 3 | Elsewhere | Answered   [All projects v]              |
|------------------------------------|                                     |
| [◐] Which provider takes over?  Urgent |  detail (4.2)                   |
|     Hull · impl via lead · blocks 2   |                                  |
| [◐] Approve writing release notes  8m |                                  |
|     OpenRig · docs-writer             |                                  |
+------------------------------------+-------------------------------------+
```

- **Filters.** A segmented row under the title row, 32 pt: "Waiting on you {n}", "Elsewhere", "Answered". Waiting on you is the default and lists only items whose current hop is you. Elsewhere lists items currently with a seat, lead or advisor, read-only. Answered is history. The M4 "Answered for you" chip is added to this row by slice 06, not now.
- **Project filter,** a compact chip at the right of the same row: "All projects" or a project name. It filters the same inbox. A project badge elsewhere opens this inbox with that filter set. When a filter hides waiting items, the chip shows "{n} more in other projects" in `text_faint` under the list.
- **Rows,** wave 4 two-line rows (45 pt):
  - Line 1: the status glyph (waiting for Waiting on you, idle for Elsewhere, Lucide `check-check` in `text_faint` for Answered), then the question in `type_body`, truncating at the end. Right slot: "Urgent" in `type_meta` `text_muted` when urgent, otherwise the age.
  - Line 2, `type_meta` `text_muted`, truncates at the end: "{project} · {asking seat} via {hops}" then " · blocks {n}" when n is above 0. Example: "Hull · impl via lead · blocks 2".
  - Answering never happens on a row. Rows only select.
- **Order.** Urgent first, then oldest first, then decision ID (W0). New items insert in order but never move the selected row or the row under the pointer. Selection follows the decision ID. When the selected item leaves the filter (you answered it), selection moves to the next row in the list, or the previous one at the end.
- **Tooltip and accessibility label:** "{question}, {urgent or not}, asked by {seat} in {project}, via {hops}, blocks {n}, {age}".
- 100 or more rows stay fast: virtualized list, selection by ID.

### 4.2 Detail

Focused detail is the only place an answer is given. Opening an item never answers it.

```text
Which provider takes over when OpenAI fails?                      Urgent
Asked by impl (core) in Hull · 8m ago · hull-v1 / 03-foundation
impl  >  lead  >  advisor  >  you

Blocks 2 tasks
  [◐] Provider fallback        core · impl
  [○] Live fallback proof      core · qa

Context
  The fallback route has no second provider configured ...    Show more
  [file] docs/reports/fallback.md

Suggested by lead
  Use Anthropic with the same model tier.
  [Use this answer ⌘↵]  [Edit]

Your answer
  ( ) Anthropic        ( ) Gemini        ( ) Ask me later
  [ Reply in your own words                                   ]
                                                  [Send ⌘↵]
```

- **Header.** The question in `type_title`, wraps to 4 lines, then "Show more". "Urgent" in `type_meta` `text_muted` on the right when urgent. Meta line, `type_meta` `text_muted`: "Asked by {seat} ({pod}) in {project} · {age} · {mission} / {slice}". A project-only question has no mission part.
- **Route.** The hops, `type_meta`, separated by " > " (a Lucide `chevron-right` 12 pt, `text_faint`). The current hop is `text` weight 600, the rest `text_muted`. A missing lead or advisor reads "no lead seat" in `status_waiting` text at that hop, never a silent skip.
- **Blocks.** "Blocks {n} tasks", then each task as a compact task row (3.2) that opens it. "Doesn't block other work" when n is 0.
- **Context.** The request's summary and evidence links. Long text collapses after 6 lines with "Show more". Transcripts are linked, never inlined.
- **Suggestion.** Only when the asking seat or a lead supplied one: "Suggested by {seat}" (`type_label`), the suggestion in `type_body`, then **Use this answer** (primary, ⌘↵ while focus is in the detail and no editor is focused) and **Edit** (copies it into the reply editor, and the record keeps that it was edited). Without one: "No suggestion yet" in `type_meta` `text_muted`, and the answer area below is fully usable. Slice 06 adds confidence words and Why this answer to this block, nothing else.
- **Your answer,** by question kind:
  - **Choose.** One button per option, in the request's order, 28 pt, radius 6, `border_strong` outline. One tap on an option records that answer. Keys 1 to 9 pick an option while focus is in the option group. Options carry their typed limits ("up to 500 characters", "must stay in Hull") as a `text_faint` line under the button.
  - **Resolve block.** A reply editor (`type_body`, 3 lines then scrolls, IME safe) and Send (⌘↵). Required text is enforced on Send: "Write an answer first."
  - **Approve an action.** The exact action and its consequential arguments in a `type_mono` block on `surface`, radius 6, padding 8/12, before any button. Then Approve, Reject and, if allowed, Defer. Approve is never the default button and never bound to plain Return. If the request requires explicit confirmation, Approve opens a confirm: "Approve {action}? This lets {seat} {plain consequence}." with Cancel (default) and Approve. Reject opens an optional reason field. Approving an action is never shown as "Reply".
  - A short note field ("Add a note, optional") sits under every kind. The note explains. It never changes what was approved.
- **Focus.** Opening detail focuses the question heading, not a button, so Return does nothing until you move to a control. Tab order: Show more, route, blocked tasks, context links, Use this answer, Edit, options or editor, note, Send. ⌘↵ acts only inside the focused detail. A held ⌘↵ sends once.

### 4.3 Answer states

Each state replaces the answer area with one status line, `type_meta`, plus its glyph and actions. The draft is never lost.

| State | Line | Glyph and color | Actions |
| --- | --- | --- | --- |
| Saving | "Saving your answer…" | spinner, `text_muted` | none. All answer buttons disabled |
| Recorded, not delivered | "Answer recorded · not delivered yet" | idle, `text_muted` | none |
| Delivery held | "Answer recorded · delivery held: you have control of {seat}" | waiting, `status_waiting` text | Review held messages (slice 04 held review) |
| Seat asleep | "Answer recorded · waking {seat}" | idle | none |
| Delivered | "Delivered to {seat} · {time}" | running | Open task |
| Picked up | "{seat} picked it up · {time}. The task isn't finished yet." | running | Open task |
| Changed under you | "This question changed while you were answering. Your draft is kept below." | waiting, `status_waiting` | Review the new version (shows the new question with the draft beside it). Nothing is sent |
| Answered elsewhere | "Already answered by {actor} · {time}: {answer}" | `check-check`, `text_muted` | Send a correction (a new revision, labelled "Correction") |
| Save failed | "Couldn't save your answer: {reason}. Your draft is kept." | failed, `status_error` | Retry (same command ID, so it can't record twice) |
| Seat replaced | "{seat} was restarted, so this answer needs a fresh look before it goes." | waiting | Review and send |

The status line stays in the Answered view as the item's delivery state. "Unblocked" never appears. The task's own state (3.1) says whether work moved.

### 4.4 Empty and loading

| State | Treatment |
| --- | --- |
| Nothing waiting | Centered in the list: Lucide `inbox` 16 pt in `text_faint`, "Nothing waiting on you" `type_body`, "Questions from your seats land here." `type_meta` `text_muted`. Detail pane empty |
| Filtered empty | "No waiting decisions in {project}." with a text button "Show all projects" |
| Elsewhere empty | "Nothing in progress elsewhere" |
| Answered empty | "No answered decisions yet" |
| Loading | Slice 04 skeleton rule: nothing for 150 ms, then 3 skeleton rows in `hover`, no shimmer with Reduce Motion |
| Disconnected or stale | The slice 04 banner. Rows stay readable. Every answer button is disabled with "Runtime disconnected" in its tooltip and in a line above the answer area |
| Load error | "Couldn't load the inbox", the reason in `text_muted`, Retry |

## 5. Narrow layout and Back

- **Split** when the main region is at least 720 pt wide: list 360 pt, 1 px `border`, detail fills the rest. This holds for Inbox, Tasks and Routines.
- **Single pane** below 720 pt (rail mode at 760 x 480 gives 712 pt): the list fills the main region. Opening an item replaces it with the detail and a 32 pt Back bar on top: Lucide `arrow-left` and the list name ("Inbox", "Tasks", "Routines"), `type_meta`, a compact button. Back, ⌘[ and Escape (when no editor or sheet has focus) return to the list with the same row selected and focused.
- The decision detail keeps its answer area visible at 760 x 480. The context block collapses first.

## 6. Notifications

Local macOS notifications only, while Hull runs. W0 policy, in words:

### 6.1 When

- A decision newly becomes Waiting on you.
- An answer or routine result couldn't be delivered and needs you.
- Nothing else: no banner for routine success, for each escalation hop, for edits, or for an item the inbox is already showing in the front window.

### 6.2 What it says

Generic by default, on the lock screen too. No question, project or seat name.
- Title "Hull", body "A decision is waiting for you."
- Title "Hull", body "Something couldn't be delivered. Open Hull to check."
- Several at once collapse into one: "{n} decisions are waiting for you."

A richer preview is a later, explicit opt-in setting (palette `Settings` group). It is not in W5.

No user-visible field of a notification carries a decision ID, task ID, project or seat name. That includes the subtitle, thread identifier and summary argument. The ID needed to open the right item lives only in the private userInfo payload.

### 6.3 Opening one

Clicking a notification brings Hull forward, selects Inbox and the decision, and re-reads it first. If it was answered or changed meanwhile, the detail shows that state (4.3), never a stale question with live buttons.

### 6.4 Badge and denied permission

The Dock badge is the Waiting on you count, cleared at 0. If notifications are denied, nothing nags. The inbox, the sidebar count and the badge still work. Hull asks for permission the first time a decision becomes Waiting on you, not at launch.

## 7. Layout values

| Value | Use |
| --- | --- |
| 360 pt | list pane width in a split |
| 720 pt | main-region width below which lists go single pane |
| 560 pt | composer and routine editor width, as the palette |
| 32 pt | Back bar and inbox filter row height, as the tab strip |

All spacing, radius, type, color and row heights come from U2a and wave 4.

## 8. Palette and keys

New actions follow palette brief 7.1 (stable ID, group, reason wording). The shortcut column is the full list of new bindings.

| ID | Label | Group | Binding | Unavailable when |
| --- | --- | --- | --- | --- |
| `nav.inbox` | Go to inbox | Go to | ⌘⇧I | never |
| `nav.work` | Go to work | Go to | none | "No project open" |
| `nav.routines` | Go to routines | Go to | none | "No project open" |
| `nav.next_decision` | Go to next decision | Go to | none | "Nothing waiting on you" |
| `work.new` | New work… | Work | ⌘N | "No project open" |
| `routine.new` | New routine… | Work | none | "No project open" |
| `task.accept` | Accept result | Work | ⌘↵ in task detail | "Nothing to review" |
| `decision.use_suggestion` | Use suggested answer | Inbox | ⌘↵ in decision detail | "No suggestion yet" |
| `routine.run_now` | Run routine now | Work | none | "No routine selected" |
| `routine.pause` / `routine.resume` | Pause routine / Resume routine | Work | none | "Already paused" / "Not paused" |
| `view.back` | Back | View | ⌘[ | "Nothing to go back to" |

- Icons: `inbox`, `list-todo`, `repeat`, `calendar-clock`, `plus`, `circle-check`, `play`, `pause`, `pencil`, `trash`, `arrow-left`, `chevron-right`, `check-check`, `clock`. Each returns its SVG at Lucide tag 1.61.0 (checked 2026-10-23). Add them to the U2a 3.4 table in the W5 PR that first uses them.
- Seat and Run actions keep needing a selected seat. From Inbox or Work they show "No seat selected", the existing palette brief 7.1 reason.
- The empty-query palette adds "Go to inbox" to its Actions when Waiting on you is above 0.
- ⌘⇧I, ⌘N and ⌘[ are not bound in Hull today (checked in `crates/app/src` on main 2b152b9). They go through the app, so a focused terminal never sees them.
- ⌘N is New window in many Mac apps. Hull opens one main window today (plus About) and has no New window command, so ⌘N means New work. If a New window command is ever added, it takes ⌥⌘N and ⌘N stays New work. The binding shows as a keycap on the palette row and in the Work plus button tooltip, so it is discoverable.

## 9. Accessibility, motion and themes

- **VoiceOver.** Destination rows read "Inbox, 3 waiting on you" and "Work". Decision detail reads in visual order: question, urgency, asker, route ("route: impl, then lead, then advisor, now you"), blocked count, suggestion, options. Answer state changes (4.3) are announced once, politely, with the status line text. Streaming transcripts are not re-read.
- **Keyboard.** Every path in sections 3 to 5 works with no pointer. Focus ring is keyboard-only (U3-8 rule).
- **IME.** Outcome, Done when, reply, note and the time zone search accept composition. Return commits composition only. ⌘↵ and Escape never fire during composition.
- **Selectable text.** Questions, context, suggestions, answers and history lines can be selected and copied.
- **Motion.** Sheets and Back appear without animation. Hover fades follow wave 4. Reduce Motion makes everything instant.
- **Themes and contrast.** Both appearances, Increase Contrast per C8. Every status word is text, so grayscale passes C10.

## 10. Reference board

Every Mobbin screen below was returned by `search_screens` (platform web) for the query shown on 2026-10-23 and inspected at full resolution. Images are cited by URL only and not redistributed.

| Use | Reference | What to take | What not to take |
| --- | --- | --- | --- |
| Inbox list beside detail, approve and decline | [Lemni inbox](https://mobbin.com/screens/31c9c03a-dff3-4ab4-9710-b2990d13adbe). Query: "inbox list with selected item detail and approve reject actions". An inbox list with one selected item, a draft email with Decline and Approve under it and "Waiting for approval" below, and a details rail with status, priority and assignee. | The waiting state shown in words under the action, the action buttons next to the thing being approved, and list selection kept while the detail is open. | The permanent third details rail. It does not fit 1280 x 800 with Hull's sidebar. |
| Inbox with filter tabs and Back | [Plane inbox](https://mobbin.com/screens/849ec3f0-a1f0-4699-85eb-f895f7330036). Same query. A narrow inbox with All and Mentions tabs, a back arrow next to the title, two-line rows (title, then ID and age), and the selected item's detail beside it. | Two-line rows with a muted second line, filter tabs over the list, the Back affordance in the list header. | Unread count dots as the only signal. |
| Grouped task list | [Linear All issues](https://mobbin.com/screens/610d34b6-6ad8-45ab-80fb-2107b31ed01e). Query: "task list grouped by status with assignee and project". Collapsible In Progress, Todo and Backlog groups with counts, one-line rows with status glyph, title, chips and a right-aligned date. | Groups by state with a count, one line per task, the date right-aligned, the same glyph shape per group. | Label chips on every row. Hull keeps one middle meta string. |
| Lightweight capture | [Linear new issue](https://mobbin.com/screens/ffa2e456-85c7-4005-b361-de79dc6b6dc7). Query: "Linear new issue modal". A compact modal over the project with a title, body, a chip row (status, priority, assignee, project) and Create issue. Same screen cited in [missions research](../research/missions-adhoc-work.md). | One chip row for target and scope, one primary action, the project visible behind. | Save as draft and the Create more toggle. |
| Schedule editor | [Snowflake schedule a notebook task](https://mobbin.com/screens/e6095f0b-0414-4032-a454-9cd3b351edb9). Query: "Snowflake schedule notebook task with timezone". Owner role, Weekly on Monday, 01:01 AM, a named zone, and a summary box "At 01:01 AM, only on Monday, America/Los_Angeles" above Create. Re-inspected for W4 as the plan asks. | The plain-language summary with the named zone right before Save, owner shown as a required field. | No next runs, DST or missed-run rule is shown. Hull adds those (3.6). |
| Run history | [Databricks job runs](https://mobbin.com/screens/1bd9f80c-3c2d-46ba-bd06-b6177a78ebdb). Query: "scheduled job run history with next run time and pause". A job page with Run now, a runs list (start time, launched manually, duration, status word) and a Schedules section. | Run now beside the job name, each run as a row with its trigger and a status word. | The duration chart and the right details column. |
| Routine list | [Snowflake task graphs](https://mobbin.com/screens/9c20b48a-7605-41fc-b000-c8ca4b18771e). Same query. A task table with schedule, last run status ("Succeeded", "Unknown") and last run age. | The last state as a word, "Unknown" kept honest rather than guessed. | Uppercase column headers (C13), colored run counters. |

Rejected after inspection: [Front inbox](https://mobbin.com/screens/f8d50b8f-91bc-4da5-a4de-c18747647721) (same inbox query). Its useful parts duplicate Lemni and Plane, and its overflow menu of mail actions does not apply.

Gap: no inspected screen shows a routed question with its hop chain, a recorded-but-undelivered answer, or a DST note in a schedule preview. Sections 4.2, 4.3 and 3.6 are Hull's own design, from the [decision inbox research](../research/decision-inbox.md) and the W0 decisions. The W6b native walkthrough proves them, not a reference.

## 11. Acceptance checklist (W4, graded in W5 and W6b)

These rows apply U2a C1 to C14 to the slice 05 surfaces, plus the checks specific to this slice. Capture method, as for slice 04: `docs/scripts/ui-capture`, light and dark, 1280 x 800 and 760 x 480, 2 runs with identical hashes. A failing row is a finding in the slice `proof/visual-review.md`.

| # | Check | Pass rule |
| --- | --- | --- |
| W4-1 | Tokens | Every value maps to U2a, wave 4 or section 7 (C3). |
| W4-2 | Contrast and themes | C1, C2, C7 and C8 hold on the sidebar destinations, task list and detail, composer, routine list, detail and editor, inbox list and detail, in both themes. |
| W4-3 | Not color-only | Every task state, decision state and occurrence result is readable in grayscale by word or glyph shape (C10). The rail Inbox dot has its count in tooltip and label. |
| W4-4 | Keyboard | Keyboard only: open Inbox (⌘⇧I and sidebar), answer by option, by suggestion and by reply, create work with and without scope, accept a result, create, edit, pause, resume and run a routine, and go Back at 760 x 480. Focus is visible throughout (C4), and every sheet's Escape returns focus to its origin. |
| W4-5 | No answer from a row | No key or click on an inbox row records an answer. Return on a freshly opened detail records nothing. |
| W4-6 | One answer | Double click and held ⌘↵ each record one answer. When another actor answers first (a second client or the lead), the open detail shows "Already answered" (4.3). |
| W4-7 | Honest states | Each 4.3 state and each 3.1 state appears with its exact words. "Unblocked" and "Approved" for review never appear. Accept appears only on Needs review. |
| W4-8 | Composer | Default target names the lead. No-lead blocks Create with the reason. Invalid scope shows its error on Create. Cancel creates nothing. |
| W4-9 | Routine editor | Preview shows zone, offset and next three runs. Awake notice is next to the preview. Fold, gap, past one-off, repeated one-off and every zone error show their 3.6 words. |
| W4-10 | VoiceOver | Rows and details read in the section 9 order. Answer state changes are announced once. |
| W4-11 | IME | Composition in every text field commits without submitting (Japanese and Chinese input). |
| W4-12 | Truncation and minimum size | Long outcomes, questions, seat, project and zone names truncate per 3.2 and 4.1, full text in tooltip and label. At 760 x 480 every list goes single pane with Back, and the answer area stays visible (C5, C6). |
| W4-13 | Volume | 100 waiting decisions and 100 tasks scroll without dropped selection. New items don't move the selected row. |
| W4-14 | Notifications | Generic text only. No banner for routine success, escalation hops or an item already visible. Denied permission leaves inbox, count and badge working. Opening a stale notification shows the current state. |
| W4-15 | Reduce Motion | Sheets and Back appear without animation (C9). |
| W4-16 | Copy | Plain wording, sentence case, no em dashes, the words in this brief only (C13). |

### Fixture states for W5

ui.impl's fixture set must cover, so each can be captured: empty, filtered-empty and loading inbox. Urgent and normal rows, 100 rows. Each question kind with and without a suggestion. Every 4.3 state. Task list with every 3.1 state, long outcome, project-only and slice-bound tasks. Composer default, no lead, invalid scope, saving and save failed. Routine list enabled, paused, running and error. Routine detail with every history row in 3.5. Editor with fold, gap, past one-off and an unknown zone. Disconnected banner over Inbox and Work.

Unverified: no slice 05 UI exists. This brief is checked against the plan, the W0 decisions, U2a, the palette brief and polish waves 1 to 4 only. Native screenshots, VoiceOver and IME runs happen in W5 and W6b.
