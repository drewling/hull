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
[ +    model chip                                           Send     ]
```
In Hull chat, seat chat and tiles, align “You” and the user’s bubble to the right. The bubble hugs its content up to 560pt or the available width, with left-aligned text, 12pt horizontal and 4pt vertical padding, an 8pt radius and the solid surface fill. Keep relayed messages with their sender on the left.

Use the compact solid surface for messages and reports from other seats. Label the sender with “Message from Reviewer” using the real sender name. Show up to three lines in muted text. For longer messages, “Show full message” reveals the complete formatted body in place and “Hide full message” restores the preview. Keep Copy working on the full text. Leave human turns, direct answers and tool receipts unchanged.

In the File viewer → Circular header controls frame, reserve 240 pt for File or Changes beside the resizable tree. When the tree, preview and chat cannot fit together, use the existing viewer-only layout. Hiding the tree returns its space to the preview and restores chat when it fits.

In Project files, mark modified (M), added (A), deleted (D) and untracked (?) files at the trailing edge. Explain each marker in the accessible name and tooltip. Keep the tree and open preview current as files change. In the existing header, switch between File and Changes for changed text. Changes compares the current working copy with HEAD, including staged edits. Show removed lines with a minus and added lines with a plus, preserving context. Deleted files open directly to Changes. Keep the existing file preview for clean files and non-repositories. Both disclosures and preview controls support keyboard focus and activation.

The 49px header is one row. It keeps the breadcrumb left, truthful usage right, and the plan trigger immediately after Seat actions. The plan trigger stays visible during loading or read failure; only a successful empty read hides it. The 272px popover is anchored to the trigger, scrolls its plan within the available height, and never pushes the composer. Its error Retry is a filled 144×28 primary button.
The seat composer carries the same Context ring as Hull chat, between Dictate and Send (see [Context meter](../previews/context-meter-light.png)); header usage stays cost and cache, not context.
Secondary: the `...` menu holds Clear chat and Copy seat id. Clear chat starts fresh provider context, keeps durable history searchable and returns to the empty chat state. Hover or focus shows a Copy icon on each message and tool row (tooltip "Copy"; tool rows copy the full response). A left-edge turn navigator represents loaded user turns only; it identifies the current viewport turn and previews a turn and its first reply when available. Activating a selected turn scrolls to it and pauses tail following; arrow selection alone does not. The rail is bounded rather than shrinking marks for long histories; earlier turns appear as their history loads. Dense 5px pitch requires precise pointer selection; the single keyboard stop and arrows offer an alternative. The + entry uses the [same attachment picker and send behavior as Hull chat](hull.md#layout): one or more regular files up to 5 MiB each, with the prior draft and selection kept on cancel or selection errors.

## States
| State | What shows |
|---|---|
| Status | Running, waiting, idle, failed and stale status stay on the existing seat and project status surfaces. The seat chat header has no second status chip. Stop appears in the active composer for project seats and Hull chat. |
| Loading | Real header, three skeleton message blocks, composer. Never "No transcript entries yet" while loading. Retry only after a failure. |
| Empty (no run yet) | "No messages yet" centred, composer ready; sending starts the seat. |
| File selected | The chip shows a safe basename, full name in tooltip and accessibility label, and a Remove action that changes only the draft. |
| Chat errors | Load: inline line with Retry. Turn failure: one sanitized status row directly below the composer card, outside it (dictation, model and other composer errors keep their place and precedence); Edit restores the admitted message for review without sending, or Copy message preserves a newer draft. The action lasts only for the current view; the original and generic failed status remain in the transcript after reopening. |
| Plan read | Loading shows the Hull spinner and "Loading work plan…". A failed read says "Couldn't load the work plan." with a filled Retry button that starts one new read. A successful empty plan hides the trigger; loading and errors do not. |
| Plan steps | Each step shows its title and Done, Current step, Next or Waiting status. Current step marks the saved position even after interruption or reopen. Only the seat status and composer indicate live work. A stale seat's recovery step uses the waiting colour and user-facing restart wording, never red or system wording. |
| Message sent mid-run | Normal bubble plus a muted right-aligned line "Waiting for {seat}'s next turn", gone when picked up. If undeliverable: "Couldn't send. Try again." with ghost Retry. Automatic messages and Inbox answers never touch an unsent draft. |
| Project lead | Cmd-N opens the selected project's lead, or Hull chat without a project. The lead composer offers Run now and Schedule. Schedule sends the request for clarification and routine creation only after explicit Send; text and selection survive navigation. |
| Lead changed | A saved scheduled draft on the former lead stays blocked with an explanation and a Run now control for explicit conversion. An unknown lead state never silently converts or sends it. |
| Unknown run | One notice, wins over sign-in: "Can't tell if {seat} is busy right now. Sending is paused." with Refresh. Draft stays editable; Enter and Send do nothing. |
| Signed out | One line above the card with one sign-in action (routes to Settings > Providers and back with draft kept). Model chip goes quiet but still opens the menu ("Change model"); switching provider or model is never blocked. |
| Model menu | No Auto option; provider headings list configured and custom models, and the chip shows the selected provider and model. Catalog candidates follow under “More models · Availability not checked”. Show that notice once in the heading so each row has room for the model name. A signed-out provider shows Connect and any currently selected model as unavailable. A search with no match says No models match “query” and offers Clear search. Manage providers opens Settings. Sign-out of a base provider also signs out models sharing that profile. A selection applies to the next turn and survives restart; pending choices say "applies next turn" and the current chip shows "Next: {model}". Never claim account entitlement from the local catalog. |
| Model change failed | "Couldn't change the model. {seat} still uses {model}. Choose a model to try again." Chip keeps the saved model. |
| No provider | Nothing above the card. Inside it the reason "Connect a provider to start work." stays as a quiet line, so typing never hides it and the draft is kept; one filled accent Connect button (76x28, label only) sits immediately before the disabled Send, opens Settings > Providers and returns with the draft kept. The model chip stays. Connect takes the slot immediately before Send in the existing Tab order (after Run and Schedule where offered). Enter and Send do nothing. Other recovery states (Signed out, Provider check failed: "Couldn't check your providers. Open Settings > Providers." with Refresh settings) keep their line above the card until they are moved to the same pattern. |
| Compacting | Typing /compact in an idle seat clears the composer and shows a "Compacting..." tool-style row; then one centred "Context compacted · {time}" divider. The saved summary remains internal. Failure: inline line with Retry. Not offered while running. |
| Tool row | Collapsed success uses a check, muted action + target title, and an authoritative list count when available; file line counts and message excerpts stay out of the title. Other outcomes retain their existing collapsed presentation. Expanded results remain below the title row; code shows file path, language and line numbers. |
| Tiled team chats | A header icon button (tooltip "Show team chats" / "Show one chat") toggles between one seat and a tiled view of the project team. One horizontally scrolling grid: the lead fills both rows of the first column at the shared tile width; other seats stack two per column in roster order; scrolling moves the whole grid. Dragging any column divider resizes every tile; each transcript scrolls vertically. One shared composer stays in its usual place below the grid with "Replying to {seat}"; the selected tile has an accent border and the breadcrumb, usage and plan follow it. Clicking or keyboard-selecting a tile selects it; clicking the composer, hovering another tile or scrolling the selected tile offscreen keeps the recipient. Each seat keeps its own draft, reading position and Follow latest state across selection changes and horizontal scrolling. Returning to one chat opens the selected seat. Keep each internal divider continuous along the whole tile, including where the next grid cell is empty. Leave the outside of the grid unframed. Tiles load as they scroll into view. |
| Blocked by hook | One card "Blocked: {what it tried}" (or "Blocked: a tool action"), "Denied" in error colour, reason "A project rule stopped this." Never hook names, scripts, exit codes or JSON. Hidden: lifecycle lines, system prompt, empty "Tool" rows. Invalid output shows once as "Hook: Invalid JSON output"; malformed hook config shows once as a system notice with file path and line. |
| Long content | Title and meta truncate at the end; tool output scrolls inside its row past 12 lines. At 900 wide the column fills with 16 padding. |
## Keys
In “Queued message with Take back”, switching chats during submission keeps accepted text and attachments out of the restored draft. Preserve edits and failed submissions. Take back restores the message once, ahead of any new draft. The combined draft stays there when you leave and return.

In “Queued message with Take back”, Control+Return interrupts the current turn and starts the next queued message. The composer keeps the unsent draft.

Opening a seat focuses the composer; its card has a plain grey outline and no glow, and a blue ring appears only while the editor has keyboard focus. Tab: work-plan trigger, Seat actions, chat, recovery actions, then composer controls in visual order, including Remove when a file is selected and Attach file before the model; the file-picker Retry follows Send when shown. Esc in the composer goes to the chat, J and K move between messages, Esc again returns to the sidebar. Menu opens with Enter or Space. The turn navigator is one Tab stop; arrows select a loaded turn and Enter reveals it, with an accessible label and count. Reduced motion uses immediate movement. In the model menu, Up/Down skip headings and disabled rows, Enter selects, Esc returns focus to the chip, and Tab closes.
Reference: [Devin agent chat](../references/mobbin/03-devin-agent-chat.webp)

## Breadcrumb and work-plan popover
Approved live Page 03 frames: loading 98784249771, failed read 98784250080, and Seat actions 98784250394.
- The old header is replaced, not stacked. One 49px row shows Project / Pod / Seat. Omit unavailable pod names and separators; never show opaque IDs or placeholders.
- Usage remains truthful and right aligned. Keep Copy seat ID in the Seat actions overflow. The list-todo 14px trigger sits immediately after overflow; accessible labels are Show work plan and Hide work plan.
- The existing saved-plan loader is authoritative. Keep the trigger during pending or failed reads. Only a successful empty read hides it. Closing the popover does not imply an empty plan.
- Loading shows a 16px Hull spinner and "Loading work plan…". Error says "Couldn't load the work plan." and offers a filled 144×28 Retry at x16/y88; Retry begins one fresh read, never a message or tool replay.
- In the Saved work plan → Scroll error frame, the toast belongs to the open plan. The front toast uses the same glass as the composer menu. Text behind it must not show through the message. Dismiss hides only the toast. Retry requests the failed page once and keeps the visible steps. Clicking outside both closes the plan.
- The plan panel is 272px wide with 12px radius and theme surface/border. The list scrolls within available height at 760×480; it does not move the composer. The panel includes a close control and dismisses on Escape, returning focus to the trigger.
- Stop remains in the active composer, including project seats. Seat and project status remains on the existing status surfaces; do not add a header status chip.

In the shared grouped tool rows, show counts for mixed outcomes. Only successful edits count as changes. Keep failed calls individually accessible with the file in the title and one reason in the details.
