# Slice 11 progress

## Current state

Shared UI tokens are defined: `SURFACE_RADIUS` replaces `POPOVER_RADIUS` and the project-home/rail-specific aliases, and `Theme::list_row` applies square full-width interaction fills. Routines and learned/user-model surfaces use shared radius tokens. The reusable `HullRow` backs Inbox decision rows and routine-editor Tab/Shift-Tab cycling uses the shared focus helper. Sidebar project, seat, Inbox, Routines and learned rows plus palette results now use HullRow, including an inset focus ring and a clearer dark selected state. Wide keyboard focus is visible in the main pane, roster arrows no longer move the roster after focus enters the detail area, and HullRow focus rendering does not panic while building its ring. The deterministic focus cycle and dark selected/hover contrast tests pass. Shortcuts Up/Down now uses shared clamped list stepping while filter text remains editable and navigation keeps its own focus transition. This is the shared foundation, not Slice 11 completion.

The Inbox decision list, detail breakpoint, skeleton, answer field, proposal typography, choice rows, and Snooze affordance use semantic theme tokens. Decision rows grow with wrapped question text while keeping requester metadata on its own line. The detail reading column is capped at the chat width and remains left-aligned; each response choice is a full-width HullRow with hover, selected and keyboard-focus states, plus 1/2 shortcuts. Snooze and the primary Answer action stay visible in a sticky footer while detail content scrolls. Proposal evidence is explicitly labeled as prior choices behind the suggestion, stale option text is plain and struck through, and selected question rows avoid a redundant accent outline. App check, strict Clippy, and all App tests pass. This is one completed Inbox polish batch, not Slice 11 completion.

Inbox Undo follow-up #836: the 1440x900 mounted regression reproduces the former wide-entry Tab failure without forcing `detail_open=true`. The correction follows visible detail and retains the compact guard. Native light/dark verification passed at app-code head `b555e9c5` on October 29 at 12:03Z: H changes count 7 to 6, three Tabs visibly focus Undo, focus retains the toast through a 4.5-second wait, and Enter restores the original question/count 7 without answer validation. [Window-only sequence evidence and exact binary hash](https://github.com/tayoonabule/hull/pull/836#issuecomment-6496169625). Scratch Store handles and teardown were verified. Earlier `dc419fdf` native failures are historical evidence. Zero-row behavior is mounted-tested, not separately native-tested; this does not complete Slice 11.

The learned screen's evidence list has a padded, accessible “Show all” control and a keyboard-accessible “Show fewer” action that restores the three-item preview. Switching beliefs resets expansion. The list focus handler leaves nested evidence actions in native Tab order. The selected Priorities card now uses the shared hover tint so the keyboard focus ring remains the strongest signal, and Show all/Show fewer use the full-strength shared focus token at 2px. Strict App Clippy and all 364 App tests pass, with one test ignored, on this follow-up. The exact app-code release build succeeded on `d96a8ee2`; manual window captures from that app code show the selected tint in light and dark, and the focused Show all control in dark. The light expanded frame shows the Show all control without a focus ring, so light Show all focus is unverified. Before input, the app PID argv, scratch HOME/data directory and Store handles were verified; teardown was confirmed after capture. The focus/tint nits from #846 are closed. Optional Show all chevron and narrow-window evidence remain open; this does not complete Slice 11.

Inbox Refresh now sits in the header's right slot as a ghost icon with a tooltip and accessible label, retaining its reload callback. At source head `261b0aed`, scratch-only native light/dark captures show Tab reaching the first answer choice and then the answer editor. The existing routing test covers row, choices and editor mapping; its synthetic header focus test does not prove rendered header traversal. Reverse wrap and keyboard activation of Refresh remain unverified. Focused routing test, strict App Clippy and the 365-test App suite passed before capture; the exact capture-head release build passed. No real-model path was exercised. This is bounded evidence, not full Inbox keyboard acceptance.

Inbox polish I1-I6 merged in PR #911: the question list shows requester context and age, uses a 68 px minimum row height, and places Suggested inline; both question and subtitle lines truncate. The minimum height preserves uniform default rows while allowing larger user text to grow without clipping. The detail uses a question-first hierarchy, and Needs-you titles truncate with age aligned right. Inbox keyboard hints now use the editable keymap with defaults only as fallback, including context-available accept/reject/retry actions; explicitly unbound actions are omitted. The compact list shows a discoverable hint footer rather than relying on a tooltip that conflicts with row tooltips. Answer's visible label is `Answer`, its shortcut stays in the tooltip, the disabled tooltip is hosted by an enabled wrapper, and the answer field retains its accessible name. Relative ages share one formatter and update when the view rerenders, not on a timer. Hull conversation row accessibility is already supplied by `HullRow::aria_label`. The imported Inbox screen spec includes the planned review-link contract; no review-link UI is part of this change. Head `a6241a47` was source-reviewed. At that earlier checkpoint Cargo and visual verification had not yet run. Designer later passed I1 light and dark at `c37ef196`; larger-text, 7-row, narrow, disabled-tooltip and current-head sidebar-clipping evidence remain open.

Learned polish follow-up on `slice-11/learned-polish-20261030` consolidates the settings into one row system, removes the unsupported top-level breadcrumb and Inbox-learning claim, uses unscored confidence wording, and aligns evidence origins/dates and new-choice status with their actions. At `5a623cb3`, strict App Clippy and the combined workspace preview passed; QA and design reviewed N1 light/dark, N2 light/dark, and N5 load-error light/dark, and confirmed Retry is reachable by keyboard. Later source corrections address honest loading/failure status, visible disabled Update, and Retry traversal around retained populated data. Those corrections were not captured at a matching artifact. N3 empty and N5 no-snapshot load failure passed light and dark at `e8d52173`, as did Enter-collapse; N6 Show fewer, N7 and retained-snapshot failure remain open.

The Hull chat follow-up adds Runtime-backed incremental replies, follow-latest, Stop and completed-answer Copy. The empty-chat target centers the `TITLE_SIZE` greeting and composer in the 720 px column, then places the outline prompt chips in a lower grouping using theme spacing; selecting a chip fills the draft without sending. The designer source grade passed at `63258567`. Designer findings C1-C8 and the initial Clippy diagnostics were addressed in `bdfd3594`; exact-head source review found no material issues, and strict all-target App Clippy passed. The combined preview on that head built and passed workspace strict Clippy, but App tests had 399 passed, 3 failed, 1 ignored. Two Hull failures were missing debug selectors in mounted assertions; the late-completion failure exposed a nested GPUI window update that could not clear the submitted draft. Source fixes at `73320575` add selectors and defer guarded draft clearing until the current effect cycle returns the window to the app. The mounted regression changes the editor after the clear is scheduled and verifies the newer draft survives. The source was reviewed at `73320575`, then forward-merged with current main and reviewed again at `c9fd8643`. Strict App Clippy on `c9fd8643` exposed a mismatched nested `Result` match in the deferred clear callback; that correction is committed and source-reviewed at `fd949e6f`. A strict App Clippy run on `ab979341` then found missing semicolons and an overlong mounted test. The semicolons are fixed and the test is split into focused cases; the source-only correction at `a34904ad` passed exact-head source review. Strict App Clippy passed on exact clean head `7383c27b` (task `8412082h9u`, exit 0). The combined preview on `7383c27b` built and passed workspace strict Clippy, but App tests failed 3 of 404 (400 passed, one ignored): the Failed-partial mounted bounds assertion, the synthetic Inbox approval pending assertion, and the seat-detail Shift-Tab work-plan loading timeout. The approval failure remains a scheduling hypothesis, not proven by rerun; main-only isolation passed once, which does not establish causality. The partial-row failure led to an explicit `.w_full().flex_1().min_h_0()` on the GPUI transcript List at `e70639e7`; exact-head source review is clear, but the fix has not been built or rerun. No current-candidate App test or native visual acceptance run has passed. Runtime has no confirmed-cancelled turn state, so the UI does not claim “Stopped.” User-bubble Copy and code-block Copy are not implemented. Native light/dark frames, QA's small-height empty-state case, and the streaming, confirmed-versus-uncertain Stop, safe retry/failure, navigation/restart persistence, scroll-away/tail-follow and Copy checks remain pending; the hull.md acceptance checks are not yet run. Journey acceptance targets are detailed in [the screen spec](../../../../docs/design/screens/hull.md).

Runtime stop follow-up on `feat/runtime-stop-interrupt-semantics-20261031`: `Cancel` now returns only after the provider stream has been dropped, and concurrent Stop requests reuse the first durable cancellation receipt. The focused integration regression and strict Runtime Clippy pass on October 31, 2026. App pending/failure presentation and its mouse/keyboard acceptance remain open for `ui-impl-2`; this does not complete Slice 11.
## Hull conversation acceptance

The following is the intended user journey, not evidence that it works yet. Keep Hull the primary surface and do not use “delegates” or “routes” in user-facing copy.

- Open Hull, enter a first message and send with Enter; Shift-Enter inserts a line. Show the submitted message in the conversation without claiming project work happened.
- While a reply is pending, show a truthful waiting state, then render received text incrementally in order. Keep later composer edits intact and distinguish a finished reply from provisional text.
- Stop an active reply using a visible keyboard-accessible action. Show that it stopped, retain any received text, and do not claim completion or silently restart it.
- With no provider or a failed request, explain the problem and offer an available recovery action; retain the draft and transcript. If the outcome is uncertain after interruption, say so and never silently resend.
- In a long conversation, scroll back with mouse and keyboard without incoming text pulling the reader away; provide a clear way to return to the latest message.
- Copy a code block using a labeled keyboard-accessible action; verify clipboard contents match the code and give brief feedback without changing the transcript.
- Navigate away and back, then restart: restore the supported saved history and unsent draft, preserve the selected project, and indicate a reply completed while Hull was inactive. A failed history load offers Retry rather than presenting an empty conversation as fact.

## Next

Slice 13 acceptance gaps, not a designer pass:

- **Learned:** core-impl-2 and future QA: at 1280x700pt the page did not scroll on PageDown or wheel and off-screen focus did not scroll into view in QA frames at `e8d52173`, blocking Show fewer. Fix and recapture N6, N7 and failure states on the final head. The exit-from-list focus orphan also remains unverified. Designer reviews the resulting frames.
- **Inbox:** ui-impl-2 and future QA: capture and review Answered, empty/loading/error, narrow and larger-text states, plus Refresh keyboard activation.
- **Sidebar:** ui-impl owns clipped Needs you titles on the existing sidebar carrier after #932. QA and designer recheck narrow states.
- **Hull chat:** future QA supplies a populated chat bubble fixture; the designer review remains open.
- **Settings:** follow-up at app-code head `56c3f032` de-duplicates shortcut section headings, keeps Settings selected in the compact rail, and gives shortcut chips the shared focus ring. Light/dark 1440x900 window frames from that app-code head show the single Work section and focused chip. The 900x900 compact-rail selected state remains unverified because the display locked before that capture. The grey Projects bars in the immediate-launch frame are loading placeholders, not empty-state evidence. Hold to talk was visible but not exercised. Designer review and full Slice 11 acceptance remain open.
- **Whole app:** designer and future QA complete the screen-by-screen reference comparison and mouse and keyboard click-through in light and dark at 900 and 1280 widths. Main-lead owns slice review and acceptance. Earlier partial frames and simulated loader captures do not establish whole-app proof. Core-qa is currently assigned to the Slice 13 near-merge matrix; main-lead must sequence and assign these future captures.
For the next host-chat capability after #909, use one common provider-standard stream shape for host and all seats: text deltas, tool call start/arguments/done, usage, completed and error. Do not add Hull-specific public event types; recovery and reconciliation stay internal. Reuse `TranscriptView` and `TranscriptMessageBlock` for one renderer before adding host tools or richer blocks. Preserve host and project authorization boundaries and existing replay behavior. Fold this decision into the next host-chat code PR, not a docs-only PR. This is planned work, not a claim that #909 implements it.

Inbox keyboard follow-through: `3633cf7d` passes the mounted actual-header activation regression, strict App Clippy and full App suite (386 passed, one ignored), but its test initially focused the header programmatically. Native attempts after capture-route recovery did not reach Refresh. Source inspection found that Cmd-I focuses a row while the custom detail Tab cycle excludes header and footer controls. The source-only correction uses rendered native traversal and extends mounted tests to start at row entry and check reversible traversal through Undo. It has not yet been compiled or natively accepted. This follows gpui-component's `crates/base/src/root.rs` traversal and [W3C focus-order guidance](https://www.w3.org/WAI/WCAG22/Understanding/focus-order.html); old three-Tab Undo captures remain historical, not proof of the new sequence.

Loader 2 replaces the composer start spinner and renders truthful transcript Working/tool activity from the Runtime contract. At `34dc3074`, strict App Clippy and full tests passed in default (376 passed, one ignored) and offscreen-capture (377 passed, one ignored) builds. Designer and reviewer accepted simulated production-consumer light/dark, narrow, reduced-motion and finish geometry evidence in PR #864 comment 6496526452. Static contrast is above 3:1 in both themes and synthetic Finished preserves transcript position. These frames do not prove actual terminal projection/history refresh, composer-start visuals, native motion smoothness, or provider/tool execution. The isolated real `hi` attempt failed at the provider HTTP-response boundary. Normal integration of newer main retains Inbox editor Tab bindings in centralized startup setup; integration checks remain pending. PR #864 stays draft, with standalone demo and earlier rejected captures stale.
Loader 2 replaces the composer start spinner and renders truthful transcript Working/tool activity from the Runtime contract. At `34dc3074`, strict App Clippy and full tests passed in default (376 passed, one ignored) and offscreen-capture (377 passed, one ignored) builds. Designer and reviewer accepted simulated production-consumer light/dark, narrow, reduced-motion and finish geometry evidence in PR #864 comment 6496526452. Static contrast is above 3:1 in both themes and synthetic Finished preserves transcript position. These frames do not prove actual terminal projection/history refresh, composer-start visuals, native motion smoothness, or provider/tool execution. The isolated real `hi` attempt failed at the provider HTTP-response boundary. Normal integration of newer main retains Inbox editor Tab bindings in centralized startup setup; integration checks remain pending. PR #864 merged on 2026-10-29; standalone demo and earlier rejected captures remain stale. The merge does not establish the outstanding live and native proofs.

1. Refresh the README screenshots, then run the whole-app click-through and review.

## Polish ranking vs ChatGPT, Claude Code and the references (provisional)

Provisional until core-qa's one-head capture set arrives (requested 03:16Z). Ranked by first-use impact from existing light captures (dark viewed for project home only) and the shipped source, not yet side by side with the reference apps. Each gap gets re-checked against the closest reference once the frames land. Owners are suggestions, main-lead assigns.

| Rank | Screen | Closest reference | Gap a user of that app notices first | Owner | Was item |
|---|---|---|---|---|---|
| 1 | Hull chat | ChatGPT, Claude Code | Composer and transcript feel less settled: notices, mic and send states, empty and draft frames not yet graded | ui-impl-2 | composer notice removal, #843 |
| 2 | Project home | Linear project overview | Ragged seat chips and repeated "Scope unavailable" make the page look unfinished. Target: [project-home.md](../../../../docs/design/screens/project-home.md) | ui-impl | 3, 4, 5 |
| 3 | Sidebar | Linear, Zed | Settings is a text glyph, clipped provider chips in the footer, Add project row. Target: sidebar.md | ui-impl | Settings glyph, chips |
| 4 | First run | Zed onboarding, Conductor | No guided first step, add a project first. Target: onboarding.md | ui-impl | onboarding |
| 5 | Inbox | Linear Inbox | J/K hint reads as a tab, Refresh and states uneven. Target: inbox.md | ui-impl-2 | Inbox hint |
| 6 | Learned | Apple Settings detail | Typed breadcrumb chevron, disabled Update now with no reason, Keymap link. Target: learned.md | core-impl-3 | breadcrumb, Update now, Keymap |
| 7 | Routines | Codex automations | Empty state is blank. Target: routines.md | core-impl-2 | Routines empty |
| 8 | Project menu | Linear, Zed menus | Inline button row instead of a popover. Target: sidebar.md | ui-impl | project menu |
| 9 | Dark mode | all | No dark coverage on most screens, Hull icon dark | core-qa | dark, Hull icon |
| 10 | Seat view, New Work, Settings, palette | Zed, Zeron | Not yet compared, waiting for captures | designer | none |

## Screen defects: Settings and seat view vs Zeron (frames viewed, app not run)

Evidence: real Zeron `appshots-settings-light-1100.png`, `appshots-transcript-dark-1100.png`, `sidebar-layout/detailed.png`. Real Hull frames: Settings (Shortcuts page) `ui-impl-combined-fa8c8bd3/settings-light.png`, seat detail `current-ux-light/seat-detail.png` (older head, collapsed rail). No current-head populated seat frame exists yet, so seat items marked (old frame) need a re-check once core-qa's set lands. Owners are suggestions, main-lead assigns.

| # | Screen | Issue | Fix | Owner |
|---|---|---|---|---|
| S1 | Settings | Sidebar Settings opens a page titled "Shortcuts" and nothing else. A user looking for Settings finds one list. Zeron's Settings is a titled page of grouped rows. | Title the page "Settings" with "Shortcuts" as its first section heading, or label the sidebar item "Shortcuts". Pick one, say it once. | ui-impl-2 |
| S2 | Settings | "Open keymap file" is bare text top right, nothing says it is clickable. | Ghost button with a file icon and tooltip. | ui-impl-2 |
| S3 | Settings | Shortcut keys are plain text (`⌘K`, `⇧⌘S`). Zeron and Zed show keycaps, and the column is hard to scan. | Keycap chips, `META_SIZE`, `surface` fill, right aligned, same width column. | ui-impl-2 |
| S4 | Settings | Rows with a context line ("New Work is open") are taller than rows without, so the card has uneven rhythm. Card bottom edge reads as a doubled border. | One row height for both, context line inline-muted or fixed two-line height. One 1 px `border` per card, dividers only between rows. | ui-impl-2 |
| S5 | Settings | Group labels (General, Work, Seat, Inbox) are bold black at body size, louder than the rows. Zeron uses quiet muted section labels. | `META_SIZE`, `text_muted`, semibold, 24 px above. | ui-impl-2 |
| S6 | Settings | Filter input opens focused with a heavy accent ring before the user has done anything, which is the loudest thing on the page. | Keep focus, use the 1 px focus token at rest strength, or focus only on `/`. | ui-impl-2 |
| S7 | Settings | Only shortcuts exist. Zeron's Settings also holds voice, providers and appearance as rows with a state chip on the right. Hull keeps these elsewhere or not at all. | Out of scope for polish. Note for Slice 12: a Settings index with Shortcuts, Voice, Providers rows. | main-lead |
| V1 | Seat view (old frame) | Header says "researcher Running" while the body says "Seat unavailable". Contradictory, and the body message sits flush under the header with no gap. | Either show the transcript or one state. Body message gets `spacing::XL` top padding and is vertically centred. | ui-impl |
| V2 | Seat view (old frame) | "model unavailable" and "cost unavailable" are said twice in the header. Zeron's header is title plus one muted line and one icon. | Say unavailable once as one muted line ("Model and cost unavailable"), or drop the parts that are not known. | ui-impl |
| V3 | Seat view (old frame) | Control is an outline text button with no icon and, until the tooltip work lands, no explanation. | Keep one button, label per state (Take control, Hand back), tooltips as specified in the seat tooltip item. | ui-impl |
| V4 | Seat view (old frame) | Status chip, "cost unavailable" and Control share the right side at equal weight. | Status chip only as a coloured dot plus word, muted text for the rest, Control rightmost and the only bordered item. | ui-impl |
| V5 | Seat view (old frame) | Collapsed rail shows 12 dots with no names. A user cannot tell which seat is which without hovering. | Tooltip with the seat name on every rail dot (the sidebar item may have landed), initials or first letter inside a 20 px circle if rows stay unlabelled. | ui-impl |
| V6 | Seat transcript vs Zeron | Not graded. Zeron's transcript shows user bubble right, assistant text plain, composer pill pinned below. No populated Hull seat frame at a known head, so no verdict. | Needs one populated seat frame, light and dark, from core-qa. | core-qa |

Not judged: hover, motion, and anything that needs the running app.

## Sidebar status cues vs Linear and Claude Code (official sources, design-researcher, accessed 2026-10-30)

Sources: Linear Agent chat and agent-interaction docs, Linear Inbox docs, Claude Code Desktop redesign post (Apr 2026), Claude Code Agent View docs (terminal CLI, not Desktop). Claude Code Desktop documents no unread marker or Needs-you badge, so treat that as unverified, and do not credit Desktop with the CLI Agent View's grouping.

What those products do that Hull should match or already does:

- **Needs input is its own state, not unread.** Linear has awaitingInput as a distinct session status, and Agent View pins "Needs input" at the top. Hull's Needs-you list (waiting on a decision) already matches. Keep it separate from unread. Do not let an unread dot ever mean Needs-you.
- **Unread and running are independent cues.** Linear shows unread updates or the agent working as separate signals. Hull's seat dot is state, the Inbox and Hull rows carry the unread dot. Keep two channels: state colour on the seat dot, unread dot on rows only.
- **A row pairs status with one terse line and an age.** Agent View rows show name, current activity or the question, and age. Hull's Needs-you rows show the question but no age (see the Inbox defect list), and seat rows show a recorded task only when set. Add the age at the right of Needs-you rows, and keep the one-line recorded task under a working seat.
- **Counts.** Linear's badge is configurable read-state, Agent View shows a waiting count. Hull's Needs-you count is right. Do not add a second total badge on Inbox, the two numbers (Inbox 11, Needs you 11) already say the same thing twice in the frames seen, so show the count once per place.

Not claimed: no colour or animation spec from those products is adopted. Status icons stay the existing seat state dots.

## Inbox and Learned vs Zeron and Linear (real references beside real Hull frames, app not run)

Crops (kept out of git per the repo rule, paths on the designer's machine): `~/.jcode/scratch/sbs/inbox-vs-linear.png` (Linear's official Inbox docs image, dark, beside Hull Inbox dark at 8fb232ff), `inbox-vs-zeron.png`, `learned-vs-zeron.png`. Hull frames are older QA captures, so re-check each item at the current head before fixing. Routines has no real Hull frame with data and Zeron has no routine screen, so it gets no verdict here, `routines.md` stands and a QA frame is requested.

| # | Screen | Issue | Fix | Owner |
|---|---|---|---|---|
| I1 | Inbox | K/J hint sits in the tab row and reads as a fourth tab (Linear: two count pills only). | Move to footer or tooltip. | ui-impl-2 |
| I2 | Inbox | Rows show the question only. Linear shows a muted reason line and an age at the right, and dims read rows. | Add age at right, one muted requester line, dim answered rows. | ui-impl-2 |
| I3 | Inbox | Row heights are uneven (selected row grows, Suggested chip adds a line). | One fixed height with the Suggested chip inline right of the requester. | ui-impl-2 |
| I4 | Inbox | Detail stacks loud caps labels and a card before the question. | Question first, then the answers, quiet labels. | ui-impl-2 |
| I5 | Inbox | Disabled "Choose an answer" has the same weight as active controls. | Recede when disabled, drop the duplicated shortcut text. | ui-impl-2 |
| I6 | Sidebar Needs-you | Titles clip on the left ("ve merge now..."). | End-ellipsis, age at right. Verify at the current head, a later head may have fixed it. | ui-impl |
| L1 | Learned | Three card styles on one page. Zeron uses one row card per setting. | One row card style. | core-impl-3 |
| L2 | Learned | Controls sit in a loose wrapping line. | One setting per row with its state chip at the right. | core-impl-3 |
| L3 | Learned | Breadcrumb ends in a chevron with nothing after it. | Drop it on a top-level page. | core-impl-3 |
| L4 | Learned | Selected belief group has a heavy accent border that reads as error or focus. | Use the quiet row fill, keep the ring for keyboard focus only. | core-impl-3 |
| L5 | Learned | "1 new choice" floats with a void under it. | Tie it to the Update now row. | core-impl-3 |
| L6 | Learned | Section labels louder than the beliefs. | Quiet muted labels. | core-impl-3 |

Not judged: hover and motion.

## #843 PTT voice UI, source review at 15719ebd (source only, app not run, no frame graded)

Read `voice_controls.rs`, `seat_view/voice.rs` and the shared strings. States present: Ready, Starting, Recording, Transcribing, Cancelling, Draft, DraftEdited, Failed, plus model missing.

Works: Dictate is an icon button with tooltip and accessible label, Space and Enter activate it through the focus wrapper, Record disables when the model is missing and re-enables when the assets appear (2 s poll, error cleared), Recording has an accent-bordered mic indicator, "Listening. Release to insert." and a 5 s countdown, Stop and Cancel are separate labelled buttons with tooltips, Failed leaves Record enabled.

| # | Where | Defect | Fix | Owner |
|---|---|---|---|---|
| P1 | `seat_view/voice.rs:15-18` | Both missing-model strings put `hull voice install` in literal backticks, which render as backtick characters in the UI. | Drop the backticks, or render the command in the mono face. | core-impl-2 |
| P2 | `voice_controls.rs` render_button | Disabled Record builds its tooltip as "reason · chord" when a shortcut exists, so the tooltip advertises a shortcut that does not work. | When record is disabled show the reason only. | core-impl-2 |
| P3 | `voice_controls.rs` render_button | The tooltip rides on a disabled kit Button. Not verified that a disabled button shows it. | QA frame of the hover on the disabled mic. If it does not show, wrap in a div that owns the tooltip. | core-qa then core-impl-2 |
| P4 | `voice_controls.rs` Transcribing | Only a Cancel X and the text "Transcribing locally…", no motion mark, so it can look frozen. | Add the shared Loader mark before the text. | core-impl-2 |
| P5 | `seat_view/voice.rs` Draft | "Voice draft · editable. Send remains a separate action." is long, `flex_shrink_0` at `META_SIZE`, so it can push the composer chips off a narrow window. | Allow shrink with end-ellipsis and move the full text into the tooltip. | core-impl-2 |
| P6 | Recording | Four items in the pill at once (indicator, Cancel, status, Stop) with Cancel and Stop equal weight. | Make Stop the accent-filled primary, Cancel ghost. | core-impl-2 |
| P7 | Hold press | `on_mouse_down` is on the whole control wrapper and the button also has `on_click`. Not verified that a quick press-and-release does not start and stop twice. | QA check: tap Dictate once, expect one recording. | core-qa |
| P8 | Copy | Stop tooltip "Stop and transcribe" and Cancel have no Esc hint. | Add the shortcut once it is bound, only if it works. | core-impl-2 |

Not judged: the shipped frames, motion, and the real microphone path.

## Slice 11 acceptance checklist (grade the whole capture set in one pass)

Rule: one head sha for every frame, window-only, light and dark, stated in the filename. A frame from another head is not graded. For each screen below mark Pass or Gap, and for a Gap name the item in this file.

| # | Screen | Closest reference | Pass when |
|---|---|---|---|
| 1 | Hull chat (empty, with turns, running) | ChatGPT, Claude Code, Zeron composer | Greeting and composer centred with outline chips, Send becomes Stop while running, Copy on code blocks, no stray notices, mic states per #843 list |
| 2 | Project Home | Linear project overview | One line per work item, status in a fixed leading column, seat chips in an equal grid, "Scope unavailable" said once, counts agree |
| 3 | Sidebar | Linear, Zed, Zeron | Settings gear a real icon, Add project row, no left-clipped titles, one count per place, popover project menu, tooltips on icon buttons |
| 4 | Onboarding | Zeron project selector | One step at a time, wide primary, quiet Skip, 560 px column |
| 5 | Inbox | Linear Inbox | Two tabs only, fixed row height with age, question first in detail, quiet disabled primary |
| 6 | Learned | Zeron Settings | One card style, one setting per row, no trailing breadcrumb, quiet selection, quiet labels |
| 7 | Routines (with data) | Codex automations | Real rows, enabled and paused clearly different, empty state with one action |
| 8 | Seat view (populated) | Zeron transcript | Header says each fact once, one state, Control is the one bordered item, transcript text plain with user bubbles |
| 9 | Settings | Zeron Settings | Page title matches the sidebar item, keycaps, one row height, quiet group labels |
| 10 | Palette and New Work | Zed, Linear Cmd-K | Open Hull present, grouped results, one selected row, keyboard path shown |

Each screen also checks: hover, selected and focus ring present on rows (stills cannot show hover, so QA records one hovered frame per screen), long and short text, and that dark has no contrast below the token fixes already queued.

## Settings and seat view defects re-checked at 42fe0dcf (source only, app not run)

Read `shortcuts_view.rs`, `shell/widgets.rs`, `shell/sidebar_rows.rs`, `shell/sidebar_rendering.rs` at `42fe0dcf`. QA grades only the Open rows.

| # | Status | Evidence at 42fe0dcf |
|---|---|---|
| S1 page title | Open | Page header still `"Shortcuts"` (`shortcuts_view.rs:640`), sidebar item says Settings. |
| S2 Open keymap file | Open | Still a ghost `Button` with label only, no icon, no tooltip (`:652`). It is a real button, so a lower priority than listed. |
| S3 keycaps | Open | Shortcuts view builds a plain `display` string, no `Kbd` (Kbd is used only in Inbox detail and keymap.rs). |
| S4 row height rhythm | Partly fixed | Rows use `min_h(SHORTCUT_ROW_HEIGHT)`, so only rows with a notice grow. Needs one frame to confirm the card edge. |
| S5 group labels | Open | `render_group` title is `LABEL_SIZE`, `SEMIBOLD`, `theme.text`, still the loudest text. |
| S6 filter ring | Unclear from source | Filter is focused on open (`:457`), ring colour is the kit's. Needs a frame. |
| S7 Settings index | Out of scope | Slice 12 note. |
| V1 Running vs Seat unavailable | Open | `detail_status_pill` and the body message are separate, no single-state rule in source. Needs the populated frame. |
| V2 unavailable said twice | Open | Header still renders `"· {pod} · model unavailable"` and `"cost unavailable"` (`widgets.rs:1427,1436`). |
| V3 Control button | Open | Header still ends with `disabled_detail_action("Control")`. The seat tooltip item (qitem 15529) is not visible at this head. |
| V4 right side weight | Open | Status pill, faint cost text and Control still sit at equal weight. |
| V5 rail dots without names | Fixed | `sidebar_rows.rs` rail rows carry a tooltip with the seat name and status (`:150`, `:324`). |
| V6 seat transcript | Ungraded | Needs a populated frame, requested from core-qa at the #901 head. |

Other: sidebar `+` now has a tooltip ("New project. Press Tab to focus."), project actions button has "Project actions", needs-you titles have a tooltip (`sidebar_rendering.rs:894`), so those audit rows are fixed.

## Sidebar keyboard review at 42fe0dcf (source only, app not run, Slice 12 item 4)

Read `shell/sidebar_rendering.rs` (project, mission and slice row handlers), `shell/sidebar_keyboard.rs` (`handle_key`, flyout dismissal), `shell/key_handling.rs` (roster Up, Down, Tab, Enter) and the New project button.

Works: Up and Down walk the tree through one `SidebarKeyboardTraversal`, Left goes to the parent and Right to the first child, Home and End jump (tree rows), Enter on a project switches to it and returns focus to the flyout trigger, Tab or Esc closes the flyout and restores focus, Down from New project enters the tree, `is_held` is ignored everywhere, focus ring and scroll-to-item follow focus.

| # | Finding | Fix | Owner |
|---|---|---|---|
| K1 | Mission and slice rows (`sidebar_rendering.rs:1141`, `:1242`) have their own key handlers with no Home and End, while seat and pod rows (`sidebar_keyboard::handle_key`) have them. Same tree, two behaviours. | Route mission and slice rows through `traversal_wrapper` too. | ui-impl |
| K2 | Project row Left does nothing when the flyout is closed (wide sidebar), but collapses the tree in the flyout. Right in the wide sidebar only moves focus. | Fine if intended. Otherwise make Left collapse and Right expand in both, matching the flyout. State it in sidebar.md either way. | ui-impl |
| K3 | Project row Enter works only `if active` (not archived), and nothing handles Space on any custom row handler. Whether the kit Button handles Space on its own is not verified from source. | One QA keyboard frame: focus a project row, press Space. Add "space" beside "enter" if it does nothing. | core-qa, ui-impl |
| K4 | The "up" and "up if active && flyout" branches at `:274` and `:278` are identical, dead duplicate. | Delete one. | ui-impl |
| K5 | New project tooltip reads "New project. Press Tab to focus." The button is invisible until hover or focus, and the instruction is shown to mouse users who do not need it. | Tooltip "New project", keep the focus reveal. | ui-impl |
| K6 | "Collapse and Expand swap": there is no labelled Collapse or Expand control at this head. `project_tree_expanded` changes only through Right and Left in the flyout, and is forced true when the flyout opens. I cannot review a swap that is not in the source. | Say which control this meant, or whether it is a later change. | main-lead |

Focus order from source: Settings gear and project header row, New project, project rows, then the open project's tree (Missions, slices, pods, seats), Routines, What Hull has learned, Settings, footer. No trap found. Not verified: actual tab stop count, and Shift-Tab out of the flyout, both need one QA keyboard frame sequence.

## Interaction states audit, sidebar and seat view (source read at origin/main, not run)

`HullRow` gives hover, selected and pressed (`Theme::list_row`), and focus ring plus tab stop only when `.focusable()` or `.track_focus()` is set. `Button` brings its own states. Gaps:

| Where | Missing | Fix |
|---|---|---|
| `widgets.rs` sidebar-settings (wide row) | focus ring and tab stop, tooltip (rail version has both) | `.focusable()`, tooltip |
| `widgets.rs` sidebar-inbox | focus ring and tab stop, no tooltip | `.focusable()` |
| `sidebar_rendering.rs` project-routines, project-user-model | focus ring and tab stop | `.focusable()` |
| `sidebar_rendering.rs` project row (Button) | Button hover is kit ghost, not full-row `list_row` fill, so it differs from seat rows | route through `HullRow` or match fill |
| `sidebar_rendering.rs` new-project (+) | hidden until header hover, shown on focus, ok. Tooltip "Add project" missing | `.tooltip` |
| `sidebar_rendering.rs` needs-you title Buttons, mission and slice Buttons | ghost Button hover, not `list_row`, no tooltip for truncated titles | HullRow plus tooltip with full title |
| `sidebar_rendering.rs` inline Rename, Move up, Move down, Archive | small ghost buttons, no tooltips, replaced by popover per sidebar.md | see sidebar.md |
| `seat_view/presentation.rs` seat-control-action (Hand back, Take control) | no tooltip saying what control means | tooltip |
| `seat_view/context_inspector.rs` Copy, Close, Retry | no tooltip, fine as labelled buttons, but Copy gives no "Copied" feedback | transient "Copied" label |
| `transcript/toolbar.rs` Follow latest, Load next page, Retry | labelled, ok | none |
| `seat_todo_view.rs` plan expand toggle | `.secondary()` full-width, not a list row, no chevron hover state checked | align to row |
| `composer_pill.rs` chips (model, effort etc.) | `tab_stop(false)` with wrapper focus, ok, hover only the kit ghost, text_muted at rest | check hover frame |

Already good: seat rows (tooltip, keyboard ring), rail rows (focusable, tooltips), project actions button (tooltip, group hover), composer send and routine buttons (tooltips).

1. Refresh the README screenshots for sidebar, Inbox, learned, and composer from the running app.
2. Apply remaining radius-list items by owner, then run the Slice 11 click-through and review.

### Running defect list from existing captures (designer, 2026-10-30)

Graded by viewing existing window-only captures in `~/.jcode/scratch`. I did not run or capture the app. Each frame is named with its head or folder, and a defect needs a recheck at the current head before it is fixed if the frame is old. Light was viewed for every screen. Dark was viewed for project home only.

| # | Screen | Defect | Frame | Suggested owner |
|---|---|---|---|---|
| 1 | Sidebar, every screen | Settings icon is a text glyph, smaller and fainter than the Hull and Inbox icons. Fixed on ui-impl's branch, not on main. | `hull-compact-proof-qa-20261030b/model-check/composer.png`, `learned-evidence-focus-20261029/exact-head-light/focus-06.png` | ui-impl (ships with the sidebar PR) |
| 2 | Sidebar footer | Provider chips at the bottom are clipped at the sidebar edge ("anthropic-main -", "openai-ma"). | `hull-compact-proof-qa-20261030b/model-check/composer.png` | ui-impl |
| 3 | Project home | Seat rows have ragged columns. Seat names start at a different x because the status chips have different widths. Give the chip a fixed width or put the name first. | same frame | ui-impl |
| 4 | Project home | Active work rows repeat "Scope unavailable, 1 pending obligation, No recorded running seats" on every row. Show it once as a section note, keep rows to title and status. | same frame | ui-impl |
| 5 | Project home | The Builder seat appears in Seats and again in Seat plans with the same Stale chip. Link one to the other or drop the duplicate chip. | same frame | ui-impl |
| 6 | Inbox | The "K/J move, H snooze" hint sits on the tab baseline and reads as a fourth tab. Move it to the list footer or the detail footer. | `inbox-refresh-c379f7bb/inbox-refresh-settled.png` | ui-impl-2 |
| 7 | Inbox detail | The Record button touches the pinned footer bar. Add bottom padding so the last control clears it. | same frame | ui-impl-2 |
| 8 | Learned | Breadcrumb ends in a dangling chevron after the project name. | `learned-evidence-focus-20261029/exact-head-light/focus-06.png` | core-impl-3 |
| 9 | Learned | "Update now" is a disabled outlined button with grey text. Disabled state needs the same weight as other disabled buttons and the reason beside it should come first. | same frame | core-impl-3 |
| 10 | Learned | "Show all 5" is indented differently from the rows above it. Align it to the row text edge. | same frame | core-impl-3 |
| 11 | Settings, Shortcuts | "Open keymap file" is plain text and does not look clickable. Give it the ghost button treatment. | `ui-impl-compact-settings/settings.png` | ui-impl |
| 12 | Routines | Empty state has its only action ("New routine") far at the top right. Add the same action under the empty message. Frame is old (Oct 27), recheck first. | `sc/n-sw2/t11-routines.png` | core-impl-2 |
| 13 | Sidebar, dark | The Hull row has no icon in dark while light shows the chat icon. Frame is old, recheck at the current head. | `hull-d706bb52/dark/project-dark.png` | ui-impl |
| 14 | Coverage gap | No dark capture exists for Inbox, learned, composer, routines or settings. Owners must supply dark frames at the exact head at the Slice 11 click-through. | none | core-qa, ui-impl-2 |

## Settings #925 owner capture follow-up (2026-10-30)

Window-only default-page captures from the frozen app at `392550d47fc67b6084e5505161edf766037d9a17` were reviewed by design at 14:32Z. Light and dark 1280x900 and narrow light 760x600 passed hierarchy, row alignment, dark legibility, and narrow reflow. The review found two actual visual defects: each group's last shortcut row had a heavier bottom edge, and the Settings gear differed in size and weight from sibling icons. Source changes at `2629449b44643add34ef643685fbe8fc2c708e19` now keep a full 1 px group outline with separators only before subsequent rows, and use the shared Settings icon at the sidebar and rail icon tokens. Review cleared this source delta at 14:48Z. The wide-sidebar Settings frames on app-code head `56c3f032` show the updated group outline and sidebar icon; the compact-rail selected state remains unverified below.

The same review accepted the narrow rail and requested hover evidence for the Lead seat status-dot tooltip. QA still owes the Settings awkward-state cases Q1-Q9, including no-match, conflict, recording, reset, keymap-file error, long labels, and scrolling to the end. Existing default-page frames are attached to PR #925: `light/settings-default.png`, `dark/settings-default.png`, and `narrow/settings-default.png` in the owner-capture directory. They do not establish full Settings acceptance.

## Settings shortcut polish follow-up (2026-10-31)

At app-code head `56c3f032`, shortcut rows with interleaved actions render one heading per section, the compact-rail Settings row uses its selected state, and shortcut chips use the shared keyboard focus ring. The regression test protects section de-duplication. Release binary SHA-256: `4abfec2713ae1f811028ba98db07fdd5fbca8328ebb74cecd2ddbf7f88805c13`. Four visually inspected, window-only 1440x900 light/dark frames cover the Settings top and a focused shortcut chip; they will be attached to the follow-up PR. The compact-rail selection is source-fixed but not visually verified: the 900x900 attempt was blocked by the locked display. The immediate-launch screenshots show the Projects loading skeleton, not an empty-state result. Hold to talk was visible but not clicked; no voice or microphone behavior was tested. This follow-up does not close Slice 11 acceptance.
