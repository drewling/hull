# New Work: mission mode

Proposed, not implemented. User job: "Give work to a project without ceremony", now including "start a mission and say whether its plan is known." Contract: `docs/architecture/routine-scheduler.md`, "Proposed mission modes" (design-architect `mission-routines-contract-20261030`). Production mission creation is CLI and Runtime only today, so the App toggle is new work, not a shipped screen.

## The control

One new chip, first in the existing chip row (the other chips shift right). It is the same chip as Project, Seat and Model: 24 px, `CONTROL_RADIUS`, 1 px `border`, `text_muted`, 12 px, dropdown caret, leading icon. Label shows the current choice.

| Choice | Chip label | Menu line (muted `META_SIZE` under the name) |
|---|---|---|
| Ad-hoc (default) | "Ad-hoc" | "One task, no mission." |
| Defined mission | "Defined" | "You know the plan. Slices are set up front." |
| Open-ended mission | "Open-ended" | "The lead adds slices as it learns." |

The menu is the shared chip menu, three rows, each full width with the check on the current one. Ad-hoc stays the default and the composer behaves exactly as today. Icons: `Circle` for Ad-hoc, `Target` for Defined, `Compass` for Open-ended (use the nearest existing icons).

## Fields when a mission mode is chosen

The ask area becomes two stacked fields in the same sheet, `spacing::XS` apart. Nothing else on the sheet moves.
1. **Goal.** The existing ask textarea, same size, placeholder changes from "Describe the work…" to "What should this mission achieve?". It is the main field and keeps focus on open.
2. **Done condition.** A second textarea under it, 2 lines tall (`min_h` 56), same border and radius, `COMPOSER_INPUT_SIZE`, placeholder "How will you know it is done?". Both fields have a persistent visible label above them, `META_SIZE`, semibold, `text_muted`, `spacing::XXS` gap: "Goal" and "Done condition". Placeholders stay as hints, never the only label.
3. **Open-ended helper.** Only for Open-ended, one `META_SIZE` `text_muted` line under the Done condition: "The project lead can add slices as work progresses." (final, product-partner). Say nothing about who marks completion until the contract supports it.
4. **Mission name (design-architect and product-partner: editable).** A one-line "Name" input above Goal with a persistent visible label "Name", `BODY_SIZE`, same border and radius, placeholder "Mission name". It is a suggestion only: while the user has not edited it, it fills from the first line of the Goal. The suggestion is cut at a word boundary near 60 characters only while it is a suggestion. Once the user types in Name, it is never changed or truncated by Hull. A name over the Store limit shows the specific error inline, it is not trimmed silently. Blank Name blocks Send with "Name the mission" (new copy). Tab order starts at Name.

Mode switch and failures preserve every entered field (Name, Goal, Done): Ad-hoc to mission moves the ask text into Goal. Mission back to Ad-hoc keeps Goal as the ask and discards nothing until Send. The Done text is held, not lost, until the sheet closes.

Seat chip: for a mission it shows the designated project lead when one is known. It is not a picker. When none is known it shows muted "No project lead yet" as plain status. Create stays enabled when Name, Goal and Done are valid, because the Store only validates project and name today, and "Mission created" does not imply anything runs. No requirement line and no tooltip claims a lead is needed: any execution-specific requirement waits for its own supported state and action. No link or recovery action is shown, because none ships: Runtime provisions an uninitialized lead (`ensure_default_project_lead`), a revoked lead stays revoked and restore is a separate path with no App action. Recovery per real state is a separate proposal for design-architect and product-partner once an action exists: uninitialized (Runtime provisions it, so the chip should update, show a waiting mark meanwhile), revoked (needs a restore action, none yet, so text only).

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

The seat chip always reads "Seat · Auto" or "Seat · {seat name}", never bare, because the model chip can also say "Auto". Its accessible name is "Seat, {Auto or seat name}".

## Model chip: loading and unavailable

Seen on a fresh store: "Loading model…" plus a status line for 10 s or more, then "Saved model unavailable" with no reason or next step, and the composer jumps when it resolves.

- **One footprint.** The chip row and the status line each keep their height in every state. Resolving never moves the field, the chip row or Send. Chip width is fixed to the longest label, "Saved model unavailable", or the label truncates with an ellipsis at that width.
- **Loading.** Chip reads "Loading model…" with a small spinner in place of the icon and no chevron. The status line is empty, not "Loading saved model selection…". Send stays enabled only if a model is already chosen.
- **Unavailable.** Chip uses `status_waiting` text and border (the existing amber token), warning icon, label "Saved model unavailable", no chevron. The status line says why in one short sentence ("No signed-in provider for this model."). An outlined "Sign in" button sits next to the chip and opens Settings > Providers. It only routes there. Coming back returns to this dialog with the typed request and the selected seat and model unchanged (see [Providers](settings-shortcuts.md#providers-sign-in-status-and-retry)). **Provider copy rule.** The status line only says what is true now and what the user can do. It never says settings are unavailable while "Sign in" works. If the provider state cannot be read, say "Couldn't check your providers. Open Settings > Providers." with the same Sign in button, since Settings still opens. Never tell the user to reopen the project for a provider problem. The same rule applies to the Seat view composer notice. Send is disabled with the tooltip "Choose a model first". **No overlap.** The status line, the "Sign in" button, the model chip and the Run now/Schedule control never overlap or cover each other at any sheet width. When the row is too narrow, the chip row wraps (per the under 560 px rule) before anything is clipped, and the status line wraps to at most two lines below it. "Sign in" and "Open Settings > Providers" are the only elements that open Settings, and each is a distinct target with its own hit area.
- **Available.** Chip is the normal outline with a chevron and opens the model menu.
- **Chevron rule.** A chevron means the chip opens something. Loading and unavailable never show one.
- **Keyboard.** The unavailable chip and "Sign in" are Tab stops. Enter on "Sign in" opens Settings and returns focus to the chip row when Settings closes.
- **Both themes.** Warning styling uses existing tokens only. Check the warning text clears 4.5:1 on the composer surface in light.
- **Not allowed.** No toast, no modal, no tokens or route IDs in the reason line.

## Frames needed (core-qa or ui-impl-2 only)

Window-only, one head sha: Ad-hoc, Defined with both fields, Open-ended with helper, the mode menu open, blank-Done validation, create failed, narrow (about 700 px), light and dark for the first three.

## Cold-score remediation: examples, route status and sheet chrome

These apply to the ad-hoc composer first and carry into mission modes unchanged.

- **Example chips.** Exactly three, in a row below the composer, only while the ask is empty and unfocused-or-focused with no text: "Fix a bug", "Review a change", "Explain this project". Clicking one fills the ask with an editable starter sentence and focuses it, with the cursor at the end, and never sends. "Fix a bug" fills "Fix this bug: " (cursor after the trailing space, ready to describe it). "Review a change" fills "Review the latest change and list any problems." "Explain this project" fills "Explain how this project is organised and where to start." The chip labels do not change. (product-partner approved 18:19Z.) They disappear as soon as the ask has any text and return if it is cleared. No shuffle, no extra copy, no icons. Style: the same 24 px outline chip as the control row, `text_muted`, hover and focus like any chip, Tab stops after Send.
- **Unavailable model route, Auto mode.** One quiet status line under the chip row, `META_SIZE`, `text_muted` (not amber, not an alert): "{seat}'s model route is unavailable. Auto picks the seat when the work is accepted." {seat} is the real preview seat name. Auto and Routine stay enabled and Send stays active. Make no claim that Auto will succeed or fall back.
- **Unavailable model route, explicit seat.** Keep the current sign-in or choose-model guidance from "Model chip: loading and unavailable" and name the seat in it: "{seat} has no signed-in model. Sign in or choose a model."
- **Target chip.** Always show "Auto" or the selected seat name. Keep enough width for that value; Project and Model chips may truncate first.
- **Footprint.** The status line reserves its one-line height whether or not it has text, so showing it never moves the field or Send.
- **Send.** The active Send is the app's primary action: the same dark neutral fill as other primary buttons (light theme: near-black with white arrow, dark theme: near-white with dark arrow), not blue or grey. Disabled Send keeps the muted fill and the tooltip from "Send, validation and states".
- **Run now and Schedule.** The Routine toggle is a two-option segmented control labelled "Run now" and "Schedule", "Run now" on by default. Keep the options inside one compact outlined group. It replaces any icon-only or "Routine" label. The selected option has the `selected` fill, both options have hover, focus and a tooltip ("Run now" or "Run on a schedule"). Each option's whole segment is the click target (at least 28 px tall, padding included), not just its label text, and a click on the unselected one switches at once. Clicking Schedule never opens Settings.
- **Scrim.** The scrim behind the sheet is strong enough that rows behind do not compete: use `overlay_scrim_strong` at about 85 percent black in both themes. Check that the Project home rows are visibly dimmed beyond readability as a competing list.
- **Title and close.** Add a sheet title row: "New work" at `BODY_SIZE` semibold, left, and on the right an icon-only ghost close button (X) with tooltip "Close (Esc)". The project chip stays in the control row. This is the smallest treatment that says where you are and how to leave. Escape and a scrim click still close, and a draft with text asks nothing, it is simply kept until the sheet closes.

Frames needed (core-qa or ui-impl-2): empty with three chips, chips gone after typing, Auto with unavailable route, explicit seat unavailable, "Schedule" selected, scrim over Project home, light and dark.

## Recording state

While the mic is recording in the New Work composer:
- **One active control.** Stop is the single filled control: a solid `status_danger` square button, 28 px, tooltip "Stop recording (Esc)". The mic becomes a plain `text_muted` icon with no ring, and is not clickable while recording (disabled look not needed, it simply does not act).
- **Status line.** One line, `META_SIZE`: a small pulsing dot in `status_danger` (about 1.2 s ease, a static dot when reduced motion is on), then "Recording {m:ss}" with tabular figures so the width does not jump, then " · " and "Stop and insert transcript" in `text_muted`. Example: "Recording 0:07 · Stop and insert transcript". This is plain text that names what the square Stop control does, not a second button or a second target. It truncates from the right at narrow widths, so the time never clips. The status line keeps its one-line height so nothing moves.
- **Level.** No level meter in V1. The pulsing dot and the running timer are the live feedback.
- **Send.** The send arrow is disabled while recording (muted fill, tooltip "Stop recording first"). When recording ends, the transcribed text fills the ask and Send follows the normal enabled rule.
- **Cancel.** Esc stops and keeps what was transcribed so far. No separate discard button.
- **Sheet chrome stays.** Recording changes only the composer controls and status line. The "New work" title row and the Close (X) button stay exactly as in "Title and close" (Esc still stops recording first, a second Esc closes). The three example chips stay below the composer while the ask is empty, which it is while recording, but are inert until recording stops. Nothing is hidden to make room.
- **Project chip and sidebar agree.** The Project chip always names the project the sidebar shows as selected ("Hull" when it is selected). The sidebar says "No projects yet" only when there are no projects at all, and then the chip reads "No project". Never both a selected project and "No projects yet" in one frame. Capture fixtures must seed one state or the other.
- **Both themes.** Only existing tokens. Frames, light and dark: recording at 0:07, and recording at 1:05 to show the width holds.
