# New Work: mission mode

Proposed, not implemented. User job: "Give work to a project without ceremony", now including "start a mission and say whether its plan is known." Contract: `docs/architecture/routine-scheduler.md`, "Proposed mission modes" (design-architect `mission-routines-contract-20261030`). Production mission creation is CLI and Runtime only today, so the App toggle is new work, not a shipped screen.

Evidence: annotated crop `~/.jcode/scratch/mm/new-work-mission-annotated.png`. It is a real Hull New Work frame (QA capture at an older head, so re-check against a fresh frame) with dashed boxes marking proposed placement. No control is drawn, so nothing here is a mock. Reference: Zeron's compact picker (`zeron/docs/screenshots/compact-picker`) for a single labelled chip that opens a small choice list, and the existing Hull chip row in `composer_pill.rs`. Not taken: Zeron's slider or on and off switch, because the choice is three named options, not a level.

## The control

One new chip, first in the existing chip row (crop box 1, the other chips shift right). It is the same chip as Project, Seat and Model: 24 px, `CONTROL_RADIUS`, 1 px `border`, `text_muted`, 12 px, dropdown caret, leading icon. Label shows the current choice.

| Choice | Chip label | Menu line (muted `META_SIZE` under the name) |
|---|---|---|
| Ad-hoc (default) | "Ad-hoc" | "One task, no mission." |
| Defined mission | "Defined" | "You know the plan. Slices are set up front." |
| Open-ended mission | "Open-ended" | "The lead adds slices as it learns." |

The menu is the shared chip menu, three rows, each full width with the check on the current one. Ad-hoc stays the default and the composer behaves exactly as today. Icons: `Circle` for Ad-hoc, `Target` for Defined, `Compass` for Open-ended (use the nearest existing icons).

## Fields when a mission mode is chosen

The ask area becomes two stacked fields in the same sheet, `spacing::XS` apart (crop boxes 2 and 3). Nothing else on the sheet moves.
1. **Goal.** The existing ask textarea, same size, placeholder changes from "Describe the work…" to "What should this mission achieve?". It is the main field and keeps focus on open.
2. **Done condition.** A second textarea under it, 2 lines tall (`min_h` 56), same border and radius, `COMPOSER_INPUT_SIZE`, placeholder "How will you know it is done?". Both fields have a persistent visible label above them, `META_SIZE`, semibold, `text_muted`, `spacing::XXS` gap: "Goal" and "Done condition". Placeholders stay as hints, never the only label.
3. **Open-ended helper.** Only for Open-ended, one `META_SIZE` `text_muted` line under the Done condition: "The project lead can add slices as work progresses." (final, product-partner). Say nothing about who marks completion until the contract supports it.
4. **Mission name (design-architect and product-partner: editable).** A one-line "Name" input above Goal with a persistent visible label "Name", `BODY_SIZE`, same border and radius, placeholder "Mission name". It is a suggestion only: while the user has not edited it, it fills from the first line of the Goal. The suggestion is cut at a word boundary near 60 characters only while it is a suggestion. Once the user types in Name, it is never changed or truncated by Hull. A name over the Store limit shows the specific error inline, it is not trimmed silently. Blank Name blocks Send with "Name the mission" (new copy). Tab order starts at Name.

Mode switch and failures preserve every entered field (Name, Goal, Done): Ad-hoc to mission moves the ask text into Goal. Mission back to Ad-hoc keeps Goal as the ask and discards nothing until Send. The Done text is held, not lost, until the sheet closes.

Seat chip: for a mission it shows the designated project lead when one is known. It is not a picker. When none is known it shows muted "No project lead yet" and, under the chip row, one `META_SIZE` `text_muted` line: "A mission needs a project lead." (approved copy). Create stays enabled when Name, Goal and Done are valid, because the Store only validates project and name today, and persisting a mission is not starting work. The line states the lead-required execution truthfully and must not read as a block. After creation the mission shows the same line in its own view until a lead exists. No link or recovery action is shown, because none ships: Runtime provisions an uninitialized lead (`ensure_default_project_lead`), a revoked lead stays revoked and restore is a separate path with no App action. Recovery per real state is a separate proposal for design-architect and product-partner once an action exists: uninitialized (Runtime provisions it, so the chip should update, show a waiting mark meanwhile), revoked (needs a restore action, none yet, so text only).

Schedule, per design-architect source check: the Schedule button is the `routine_intent` toggle and submits a routine to the lead, it is not mission creation. So a mission cannot be created and scheduled in one step. When a mission mode is chosen and Schedule is on, the Schedule button keeps its on state and the draft, and Send is disabled with a muted line under the chip row: "Scheduling a mission is not available yet." (final, product-partner). Nothing is discarded, and nothing implies a scheduled mission exists. Switching back to Ad-hoc restores normal scheduling. Model chip unchanged.

## Send, validation and states

| State | Behaviour |
|---|---|
| Ad-hoc | Unchanged. |
| Mission, Goal and Done both filled | Send enabled, tooltip "Create mission (⌘↵)". |
| Name, Goal or Done blank | Send disabled, tooltip names the first missing one: "Name the mission", "Add a goal" or "Say when it is done" (new copy). Inline `status_error` line appears under the field only after the user tried to send or left the field, never on open. |
| Starting | Send becomes the waiting mark, fields read-only, same as an ad-hoc send. |
| Created | Sheet closes, the mission appears in the sidebar tree and the toast reads "Mission created: {name}". Say "started" only if dispatch is observed. Focus goes to the new mission row. |
| Create failed | Sheet stays open with every field kept. A `status_error` line above the chip row: "Could not create the mission. Try again." plus the safe reason when known. Retry is the Send button. Never close on failure. |
| Validation rejected by Store (blank after trim, conflicting replay) | Show the specific reason inline under the field it names. |
| Runtime unavailable | Same notice and disabled Send as ad-hoc today. |
| Existing legacy missions | Not affected. They show no mode, never a made-up one. |

## Keyboard

Tab order: Name, Goal, Done condition (mission only), Mode chip, Project, Seat, Model, Schedule, Send. The mode chip opens on Enter or Space, Up and Down move, Enter selects, Esc closes the menu only. Cmd-Enter sends from either field, Enter in the Done field adds a line, same as the ask field today. Choosing a mode returns focus to Goal. Tooltip on the chip: "Choose how to start this work". Accessible label "Work type, {current}".

## Narrow and long content

- Under about 560 px sheet width the chip row wraps to two rows, mode chip first, with `spacing::XS` row gap. Fields stay full width. Send stays on the first row end.
- Chip label never truncates (three short words). Menu lines wrap to two lines at most.
- Long goal or done text scrolls inside its own field after 6 lines, the sheet does not grow past its current max height.
- Light and dark: only existing tokens, no new ones.

## Words

Mission, goal, done condition (placeholder wording only), slice, project lead. Not "workspace" or "autopilot". "Defined" and "Open-ended" are Tayo's names. product-partner approved (05:10Z) the chip names and menu lines, both prompts, validation lines, "Project lead" and the chip tooltip, with the helper, toast and failure rewritten as above. Still proposals: the Name input copy, and the derived Name, locked Project lead and hidden Schedule behaviours. Full list: "Ad-hoc", "Defined", "Open-ended", the three menu lines, both placeholders, the open-ended helper, "Mission name", "Name the mission", "Add a goal", "Say when it is done", "Create mission (⌘↵)", "Mission created: {name}", "Could not create the mission. Try again.", "Project lead", "Choose how to start this work".

## Frames needed (core-qa or ui-impl-2 only)

Window-only, one head sha: Ad-hoc, Defined with both fields, Open-ended with helper, the mode menu open, blank-Done validation, create failed, narrow (about 700 px), light and dark for the first three.
