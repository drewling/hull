# New Work composer

The user gives an ad-hoc ask to a project without ceremony. The primary path is **write a request → choose a project → Send**. Send is the primary action. Compatible route and input controls remain available, secondary to that path.

## Scope and controls

- This is for ad-hoc work. Missions and slices remain optional elsewhere. Do not add a mission selector here. The unimplemented Defined/Open-ended mission-mode proposal and its Name/Goal/Done fields are out of scope.
- Keep project selection, `Seat · Auto` or an explicit seat, model selection, Run now/Schedule, voice input, and the approved example chips. They are secondary controls, not replacements for the request and Send path.
- Keep slash-command and skill discovery and invocation in the composer per GOAL-V2. Selecting a prompt command or skill may fill or edit the request, but does not send it.
- Keep the existing Run now/Schedule option. Schedule remains the existing V1 follow-up, including its prompt layers. Do not introduce a new routine mode or change the standalone Routines screen in this spec.

## Request, project, and explicit send

- The request stays editable until an explicit submit action: Send, Cmd-Enter, or the existing Start action from Cmd-K when available. Choosing a project, seat, or model, selecting an example, recording or inserting a transcript, or entering/selecting a slash-command or skill request does not dispatch work. Selecting a prompt command in Cmd-K only opens or fills the composer.
- The Project chip names the explicit submission target and may differ from the shell's active project in the sidebar. Changing the target keeps this sheet open and does not switch the shell or navigate to Project Home. Preserve each project's unsent draft under that project, and load the selected target's draft and seat options. If no projects are available, show `No project` and do not imply that a target exists.
- The seat chip always reads `Seat · Auto` or `Seat · {seat name}`, never bare, because the model chip can also say `Auto`. Its accessible name is `Seat, {Auto or seat name}`. Auto uses the existing project-scoped route resolution. An explicit seat selection routes to that seat without changing the project.
- The model chip uses the existing provider/model route. Validate the route before creating work. If a route cannot be used, show the current reason and next step, keep the request and selections available, and do not imply that work started. Returning from Settings > Providers returns to this composer with the unsent request and selections intact.
- After an explicit submit, report the actual result from the existing start or schedule path. Do not claim `Started` or `Queued` before confirmation. Keep a real failure visible with the request available for correction. Do not silently send again.

## Model chip: loading and unavailable

Seen on a fresh store: `Loading model…` plus a status line for 10 s or more, then `Saved model unavailable` with no reason or next step, and the composer jumps when it resolves.

- **One footprint.** The chip row and the status line each keep their height in every state. Resolving never moves the field, the chip row or Send. Chip width is fixed to the longest label, `Saved model unavailable`, or the label truncates with an ellipsis at that width.
- **Loading.** Chip reads `Loading model…` with a small spinner in place of the icon and no chevron. The status line is empty, not `Loading saved model selection…`. Send stays enabled only if a model is already chosen.
- **Unavailable.** Chip uses `status_waiting` text and border, warning icon, label `Saved model unavailable`, and no chevron. The status line says why in one short sentence, such as `No signed-in provider for this model.` An outlined `Sign in` button opens Settings > Providers and only routes there. Returning brings the user back to this dialog with the typed request and selected seat and model unchanged. The status line only says what is true now and what the user can do. It never says settings are unavailable while Sign in works. If provider state cannot be read, say `Couldn't check your providers. Open Settings > Providers.` with the same Sign in button. Never tell the user to reopen the project for a provider problem. The same rule applies to the Seat view composer notice. Send is disabled with the tooltip `Choose a model first` when no usable model is selected.
- **No overlap.** The status line, Sign in button, model chip and Run now/Schedule control never overlap or cover each other at any sheet width. When the row is too narrow, it wraps at the existing under-560 px threshold before anything is clipped, and the status line wraps to at most two lines below it. Sign in and Open Settings > Providers are distinct targets with their own hit areas.
- **Available.** The chip is the normal outline with a chevron and opens the model menu. A chevron means the chip opens something. Loading and unavailable states never show one.
- **Keyboard and themes.** The unavailable chip and Sign in are Tab stops. Enter on Sign in opens Settings and returns focus to the chip row when Settings closes. Use existing theme tokens only and check that warning text clears 4.5:1 on the composer surface in light and dark themes.
- No toast, modal, token, or route ID in the reason line.

## Secondary controls and examples

- **Seat and model.** Keep the existing `Seat · Auto` or explicit seat and model controls. They adjust routing only. They are secondary to the request and Send.
- **Run now and Schedule.** Keep the existing two-option segmented control labelled `Run now` and `Schedule`, with Run now selected by default. Keep both options inside one compact outlined group. The selected option uses the `selected` fill. Both options have hover, focus, and tooltips (`Run now` or `Run on a schedule`). Each whole segment is the click target, at least 28 px tall including padding, and clicking the unselected option switches at once. Choosing Schedule never opens Settings and does not dispatch until an explicit submit action. Keep the existing V1 prompt layers; do not present it as a new routine mode.
- **Examples.** Exactly three chips appear only while the ask is empty, whether focused or not: `Fix a bug`, `Review a change`, and `Explain this project`. Clicking one fills an editable starter sentence, focuses the ask, and places the cursor at the end. It never sends. `Fix a bug` fills `Fix this bug: ` with the cursor after the trailing space. `Review a change` fills `Review the latest change and list any problems.` `Explain this project` fills `Explain how this project is organised and where to start.` The labels do not change. The chips disappear as soon as the ask has text and return if it is cleared. No shuffle, extra copy, or icons. Use the same 24 px outline-chip style as the control row, with `text_muted`, hover and focus states, and Tab stops after Send.
- **Example-chip layout.** Keep every chip fully inside the modal. At narrow widths, wrap the chips within the sheet. At short window heights, the sheet body scrolls instead of letting the chips or any other content clip, overlap, or protrude past the modal edge. Keep the title and close control visible and make Send reachable. The examples remain available when the ask is empty.
- **Unavailable route in Auto.** Show one quiet status line under the chip row in `META_SIZE` and `text_muted`, not amber or alert styling: `{seat}'s model route is unavailable. Auto picks the seat when the work is accepted.` Use the real preview seat name. Auto and the existing Run now/Schedule choice remain available, and Send stays active. Make no claim that Auto will succeed or fall back.
- **Target chip.** Always show `Auto` or the selected seat name. Keep enough width for that value; Project and Model chips may truncate first.
- **Unavailable route for an explicit seat.** Keep the current sign-in or choose-model guidance and name the seat: `{seat} has no signed-in model. Sign in or choose a model.`
- **Footprint.** Reserve the status line's one-line height whether or not it has text, so showing it never moves the field or Send.
- **Send.** Send is the app's primary action, using the existing dark neutral primary-button treatment: near-black with a white arrow in light theme, near-white with a dark arrow in dark theme. Disabled Send keeps the muted fill and its existing tooltip.

## Sheet and voice states

- **Title and close.** The sheet has a `New work` title at `BODY_SIZE` semibold and an icon-only ghost close button with tooltip `Close (Esc)`. Escape and a scrim click close the sheet. Closing with a draft does not send it.
- **Keyboard focus.** Tab and Shift-Tab keep focus within the open sheet, wrapping from the last control to the first and from the first to the last.
- **Scrim.** Use `overlay_scrim_strong` at about 85 percent black so Project home rows behind the sheet do not compete with it.
- **No-project consistency.** The sidebar says `No projects yet` only when there are no projects, and then the chip reads `No project`. Never show both a valid target and `No projects yet` in one frame. Capture fixtures must seed either a real target or a no-project state.
- **Recording.** While the mic records, Stop is the single filled control: a solid `status_danger` square button, 28 px, with tooltip `Stop recording (Esc)`. The mic is muted and inactive. Show one status line with a `status_danger` pulsing dot (about 1.2 s, static with reduced motion), a tabular `Recording {m:ss}` timer, and the plain text `Stop and insert transcript`. The plain text describes Stop, not a second control. Keep the line to one height and truncate the trailing text before the time; no level meter in V1. Send is disabled with tooltip `Stop recording first`. Stopping fills the editable ask with the transcript and does not send. Esc stops and keeps the transcript so far; a second Esc closes the sheet. Do not add a discard button. When the ask is empty, the examples remain visible but inert until recording stops. Recording changes only the composer controls and status line.

Check empty and typed asks, example-chip wrapping and short-window containment, Auto and explicit-seat unavailable routes, Schedule selected, recording at `0:07` and `1:05`, and light and dark themes. Use real projects and route states in frames.
