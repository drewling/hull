# Seat view
Job: "Watch a seat and talk to it." One chat with the seat; no Transcript or Terminal tabs, no footer.
Primary action: Send in the composer (Enter; Shift-Enter adds a line). No take-control or hand-back mode.
## Layout
```text
Task title (seat name if no task)      [status chip] [...]
Role · project · model · cost · cache hit  (unknown values left out; cost reads "Tokens only" when the model has no price)
---------------------------------------------------------
Plan  2 of 4  current step           (collapsed, hidden if no plan)
   chat column, 720 max, centred
                          [user bubble, right, hugs text]
   assistant text, plain, left, unboxed   (24 gap between turns)
   > tool row: status icon, verb + target, one-line result
                 [Follow latest, centered 12px above composer when paused]
[ composer card: "Message Builder"      model chip   Send ]
```
Secondary: the `...` menu holds only supported actions (Copy seat id); hover or focus shows a Copy icon on each message and tool row (tooltip "Copy"; tool rows copy the full response). A left-edge turn navigator represents loaded user turns only; it identifies the current viewport turn and previews a turn and its first reply when available. Activating a selected turn scrolls to it and pauses tail following; arrow selection alone does not. The rail is bounded rather than shrinking marks for long histories; earlier turns appear as their history loads. Dense 5px pitch requires precise pointer selection; the single keyboard stop and arrows offer an alternative. Attach and drop stay hidden until supported.

## States
| State | What shows |
|---|---|
| Status chip | One word with a matching tooltip and accessible name: Running "This seat is working.", Waiting "This seat is waiting for something.", Idle "This seat is idle.", Failed "This seat's latest run failed.", Stale "This seat hasn't checked in recently." Never a Human or "You have control" state; show Idle or Running by run state. |
| Loading | Real header, three skeleton message blocks, composer. Never "No transcript entries yet" while loading. Retry only after a failure. |
| Empty (no run yet) | "No messages yet" centred, composer ready; sending starts the seat. |
| Chat errors | Load: inline line with Retry. Turn failure: one sanitized status row directly below the composer card, outside it (dictation, model and other composer errors keep their place and precedence); Edit and resend restores the admitted message for review without sending, or Copy message preserves a newer draft. The action lasts only for the current view; the original and generic failed status remain in the transcript after reopening. |
| Plan error | Strip says "Couldn't load the plan" with a text button "Retry". |
| Stopped seat | Plan strip reads "Waiting: this seat needs to be restarted" in the waiting colour, never red, no system wording. |
| Message sent mid-run | Normal bubble plus a muted right-aligned line "Waiting for {seat}'s next turn", gone when picked up. If undeliverable: "Couldn't send. Try again." with ghost Retry. Automatic messages and Inbox answers never touch an unsent draft. |
| Project lead | Cmd-N opens the selected project's lead, or Hull chat without a project. The lead composer offers Run now and Schedule. Schedule sends the request for clarification and routine creation only after explicit Send; text and selection survive navigation. |
| Lead changed | A saved scheduled draft on the former lead stays blocked with an explanation and a Run now control for explicit conversion. An unknown lead state never silently converts or sends it. |
| Unknown run | One notice, wins over sign-in: "Can't tell if {seat} is busy right now. Sending is paused." with Refresh. Draft stays editable; Enter and Send do nothing. |
| Signed out | One line above the card with one sign-in action (routes to Settings > Providers and back with draft kept). Model chip goes quiet but still opens the menu ("Change model"); switching provider or model is never blocked. |
| Model menu | No Auto option; provider headings list configured and custom models, and the chip shows the selected provider and model. Catalog candidates follow under More models with "Availability not checked". A signed-out provider shows Connect and any currently selected model as unavailable. A search with no match says No models match “query” and offers Clear search. Manage providers opens Settings. Sign-out of a base provider also signs out models sharing that profile. A selection applies to the next turn and survives restart; pending choices say "applies next turn" and the current chip shows "Next: {model}". Never claim account entitlement from the local catalog. |
| Model change failed | "Couldn't change the model. {seat} still uses {model}. Choose a model to try again." Chip keeps the saved model. |
| No provider | Nothing above the card. Inside it the reason "Connect a provider to start work." stays as a quiet line, so typing never hides it and the draft is kept; one filled accent Connect button (76x28, label only) sits immediately before the disabled Send, opens Settings > Providers and returns with the draft kept. The model chip stays. Connect takes the slot immediately before Send in the existing Tab order (after Run and Schedule where offered). Enter and Send do nothing. Other recovery states (Signed out, Provider check failed: "Couldn't check your providers. Open Settings > Providers." with Refresh settings) keep their line above the card until they are moved to the same pattern. |
| Compacting | Typing /compact in an idle seat clears the composer and shows a "Compacting..." tool-style row; then one centred "Context compacted · {time}" divider. The saved summary remains internal. Failure: inline line with Retry. Not offered while running. |
| Tool row | FigCraft frames 64424510994 (Collapsed) and 64424511001 (Expanded). Collapsed: check done, spinner running, dotted pending, error mark failed, waiting mark denied; right disclosure chevron, "Write todo.txt" style title, one-line result; visible status words only for Failed and Denied. Running is conveyed by its spinner and remains in the accessible status label. Expanded: check done and summary remain in the title slot with a down disclosure chevron; the raw result sits in a grey rounded block below. Preserve sanitized result text. |
| Blocked by hook | One card "Blocked: {what it tried}" (or "Blocked: a tool action"), "Denied" in waiting colour, reason "A project rule stopped this." Never hook names, scripts, exit codes or JSON. Hidden: lifecycle lines, system prompt, empty "Tool" rows. Invalid output shows once as "Hook: Invalid JSON output"; malformed hook config shows once as a system notice with file path and line. |
| Long content | Title and meta truncate at the end; tool output scrolls inside its row past 12 lines. At 900 wide the column fills with 16 padding. |
## Keys
Opening a seat focuses the composer; its card has a plain grey outline and no glow, and a blue ring appears only while the editor has keyboard focus. Tab: menu, plan strip, chat, recovery actions, composer. Esc in the composer goes to the chat, J and K move between messages, Esc again returns to the sidebar. Menu opens with Enter or Space. The turn navigator is one Tab stop; arrows select a loaded turn and Enter reveals it, with an accessible label and count. Reduced motion uses immediate movement. In the model menu, Up/Down skip headings and disabled rows, Enter selects, Esc returns focus to the chip, and Tab closes.
Reference: [Devin agent chat](../references/mobbin/03-devin-agent-chat.webp)

## Target: breadcrumb and work-plan bar (not approved, not built)
Status: target only. Frames 64424527503 (main), 64424527832 (expanded) and 64424528388 (breadcrumb) are unsaved live-guest references. The user's own words in thread 55834575529 ask to replace the old seat header with the work-plan bar. The visual states below are pending FigCraft's confirmed state list; this section does not claim approval or parity.
- The old seat header is replaced, not stacked. One header only.
- Breadcrumb: Project / Pod / Seat. The pod segment is the seat's project-local pod name, matched from SeatView.pod against ProjectRoster.pods. Omit the segment and its separator when the lookup fails or nothing matches; never show an opaque ID or placeholder.
- Current on main: the plan is an inline collapsible labelled "Work plan"; its accessible labels are "Expand work plan" and "Collapse work plan" (seat_todo_view.rs). There is no popover on main.
- Target (not built): the bar's toggle label and any popover are pending FigCraft's confirmed state list. Do not treat "Show work plan" or "Hide work plan" as implemented.
- Data for either form: the existing saved plan loader; no new plan state.
- Model, usage and status chip stay visible where the frame shows them; no second header.
