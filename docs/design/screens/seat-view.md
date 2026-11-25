# Seat view
Job: "Watch a seat and talk to it." One chat with the seat; no Transcript or Terminal tabs, no footer.
Primary action: Send in the composer (Enter; Shift-Enter adds a line). No take-control or hand-back mode.
## Layout
```text
Project / Pod / Seat                         Cost · cache   [plan] [...]
---------------------------------------------------------------
   chat column, 720 max, centred
                          [user bubble, right, hugs text]
   assistant text, plain, left, unboxed   (24 gap between turns)
   > tool row: status icon, verb + target, one-line result
                 [Follow latest, centered 12px above composer when paused]
[ composer card: "Message Builder"                                  ]
[ file chip (when selected)                                          ]
[ The full text is sent to your provider and saved in this chat when you send. ]
[ +    model chip                                           Send     ]
```
The 49px header is one row. It keeps the breadcrumb left, truthful usage right, and the plan trigger immediately before Seat actions. The plan trigger stays visible during loading or read failure; only a successful empty read hides it. The 272px popover is anchored to the trigger, scrolls its plan within the available height, and never pushes the composer. Its error Retry is a filled 144×28 primary button.
Secondary: the `...` menu holds only supported actions (Copy seat id); hover or focus shows a Copy icon on each message and tool row (tooltip "Copy"; tool rows copy the full response). A left-edge turn navigator represents loaded user turns only; it identifies the current viewport turn and previews a turn and its first reply when available. Activating a selected turn scrolls to it and pauses tail following; arrow selection alone does not. The rail is bounded rather than shrinking marks for long histories; earlier turns appear as their history loads. Dense 5px pitch requires precise pointer selection; the single keyboard stop and arrows offer an alternative. The shared composer offers a + entry that opens the native picker directly for one UTF-8 text file or PNG/JPEG image up to 5 MiB; no choice menu or file drop. A selected file appears as a removable chip with the secondary line "The full text is sent to your provider and saved in this chat when you send." directly below it; for an image the line says "Images up to 5 MiB are sent to your provider when you send." The line is visible only while a file is selected. Text or image contents join the user message only on explicit Send. Cancel, invalid selection or read failure preserves the old selection and text; validation and read errors show below the card.

## States
| State | What shows |
|---|---|
| Status | Running, waiting, idle, failed and stale status stay on the existing seat and project status surfaces. The seat chat header has no second status chip. Stop appears in the active composer for project seats and Hull chat. |
| Loading | Real header, three skeleton message blocks, composer. Never "No transcript entries yet" while loading. Retry only after a failure. |
| Empty (no run yet) | "No messages yet" centred, composer ready; sending starts the seat. |
| Text file | The chip shows a safe basename, full name in tooltip and accessibility label, and a Remove action. Directly below the chip, show the disclosure line "The full text is sent to your provider and saved in this chat when you send." only while selected. Remove changes only the draft. Send includes the complete UTF-8 text, never a truncated slice. Errors are visible below the composer and do not replace the existing selection or text. |
| File picker error | Show "Couldn’t open the file picker." below the card with a filled Retry. If a file remains selected, keep the disclosure line directly below its chip. Retry reopens the native picker; cancel leaves the current selection and text unchanged, and the + entry remains available. |
| Chat errors | Load: inline line with Retry. Turn failure: one sanitized status row directly below the composer card, outside it (dictation, model and other composer errors keep their place and precedence); Edit and resend restores the admitted message for review without sending, or Copy message preserves a newer draft. The action lasts only for the current view; the original and generic failed status remain in the transcript after reopening. |
| Plan read | Loading shows the Hull spinner and "Loading work plan…". A failed read says "Couldn't load the work plan." with a filled Retry button that starts one new read. A successful empty plan hides the trigger; loading and errors do not. |
| Plan steps | Each step shows its title and Done, Working, Next or Waiting status. A stale seat's recovery step uses the waiting colour and user-facing restart wording, never red or system wording. |
| Message sent mid-run | Normal bubble plus a muted right-aligned line "Waiting for {seat}'s next turn", gone when picked up. If undeliverable: "Couldn't send. Try again." with ghost Retry. Automatic messages and Inbox answers never touch an unsent draft. |
| Project lead | Cmd-N opens the selected project's lead, or Hull chat without a project. The lead composer offers Run now and Schedule. Schedule sends the request for clarification and routine creation only after explicit Send; text and selection survive navigation. |
| Lead changed | A saved scheduled draft on the former lead stays blocked with an explanation and a Run now control for explicit conversion. An unknown lead state never silently converts or sends it. |
| Unknown run | One notice, wins over sign-in: "Can't tell if {seat} is busy right now. Sending is paused." with Refresh. Draft stays editable; Enter and Send do nothing. |
| Signed out | One line above the card with one sign-in action (routes to Settings > Providers and back with draft kept). Model chip goes quiet but still opens the menu ("Change model"); switching provider or model is never blocked. |
| Model menu | No Auto option; provider headings list configured and custom models, and the chip shows the selected provider and model. Catalog candidates follow under More models with "Availability not checked". A signed-out provider shows Connect and any currently selected model as unavailable. A search with no match says No models match “query” and offers Clear search. Manage providers opens Settings. Sign-out of a base provider also signs out models sharing that profile. A selection applies to the next turn and survives restart; pending choices say "applies next turn" and the current chip shows "Next: {model}". Never claim account entitlement from the local catalog. |
| Model change failed | "Couldn't change the model. {seat} still uses {model}. Choose a model to try again." Chip keeps the saved model. |
| No provider | Nothing above the card. Inside it the reason "Connect a provider to start work." stays as a quiet line, so typing never hides it and the draft is kept; one filled accent Connect button (76x28, label only) sits immediately before the disabled Send, opens Settings > Providers and returns with the draft kept. The model chip stays. Connect takes the slot immediately before Send in the existing Tab order (after Run and Schedule where offered). Enter and Send do nothing. Other recovery states (Signed out, Provider check failed: "Couldn't check your providers. Open Settings > Providers." with Refresh settings) keep their line above the card until they are moved to the same pattern. |
| Compacting | Typing /compact in an idle seat clears the composer and shows a "Compacting..." tool-style row; then one centred "Context compacted · {time}" divider. The saved summary remains internal. Failure: inline line with Retry. Not offered while running. |
| Tool row | Collapsed success uses a check, muted action + target title, and an authoritative list count when available; file line counts and message excerpts stay out of the title. Other outcomes retain their existing collapsed presentation. Expanded results remain below the title row; code shows file path, language and line numbers. |
| Blocked by hook | One card "Blocked: {what it tried}" (or "Blocked: a tool action"), "Denied" in error colour, reason "A project rule stopped this." Never hook names, scripts, exit codes or JSON. Hidden: lifecycle lines, system prompt, empty "Tool" rows. Invalid output shows once as "Hook: Invalid JSON output"; malformed hook config shows once as a system notice with file path and line. |
| Long content | Title and meta truncate at the end; tool output scrolls inside its row past 12 lines. At 900 wide the column fills with 16 padding. |
## Keys
Opening a seat focuses the composer; its card has a plain grey outline and no glow, and a blue ring appears only while the editor has keyboard focus. Tab: work-plan trigger, Seat actions, chat, recovery actions, then composer controls in visual order, including Remove when a file is selected and Attach file before the model; the file-picker Retry follows Send when shown. Esc in the composer goes to the chat, J and K move between messages, Esc again returns to the sidebar. Menu opens with Enter or Space. The turn navigator is one Tab stop; arrows select a loaded turn and Enter reveals it, with an accessible label and count. Reduced motion uses immediate movement. In the model menu, Up/Down skip headings and disabled rows, Enter selects, Esc returns focus to the chip, and Tab closes.
Reference: [Devin agent chat](../references/mobbin/03-devin-agent-chat.webp)

## Breadcrumb and work-plan popover
Approved live Page 03 frames: loading 98784249771, failed read 98784250080, and Seat actions 98784250394. Evidence is under `/Users/light/.openrig/evidence/hull/p3-26-plan-read-20261124/`.
- The old header is replaced, not stacked. One 49px row shows Project / Pod / Seat. Omit unavailable pod names and separators; never show opaque IDs or placeholders.
- Usage remains truthful and right aligned. Keep Copy seat ID in the Seat actions overflow. The list-todo 14px trigger sits immediately before overflow; accessible labels are Show work plan and Hide work plan.
- The existing saved-plan loader is authoritative. Keep the trigger during pending or failed reads. Only a successful empty read hides it. Closing the popover does not imply an empty plan.
- Loading shows a 16px Hull spinner and "Loading work plan…". Error says "Couldn't load the work plan." and offers a filled 144×28 Retry at x16/y88; Retry begins one fresh read, never a message or tool replay.
- The plan panel is 272px wide with 12px radius and theme surface/border. The list scrolls within available height at 760×480; it does not move the composer. The panel includes a close control and dismisses on Escape, returning focus to the trigger.
- Stop remains in the active composer, including project seats. Seat and project status remains on the existing status surfaces; do not add a header status chip.
