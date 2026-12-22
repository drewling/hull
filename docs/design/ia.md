# Hull app map

The app's structure and jobs. The [product FigCraft file](product.figcraft) is the visual spec. See [editing and reviewing designs](README.md) and the [Mobbin references](references/mobbin/README.md).

## Structure

Sidebar, top to bottom: **Hull** conversation, **Inbox** (global count), then **projects**; the open project lists its seats, those without a pod first, then each pod's name above its seats. Footer: away switch and settings. It collapses to a 48px icon rail and never hides entirely. The main area shows whatever is selected.

- One rolled-up needs-you count sits on the open project row; seats carry no waiting badges. [Project home](screens/project-home.md) lists questions under Needs you and missions in their own section.
- In the existing [conversation](previews/transcript-bottom-edge-light.png) and [Delivered card](previews/project-home-delivered-light.png), open HTTP(S) links and local HTML pages in the browser; preserve page fragments. Other files use the existing file interaction.
- The [Delivered card](previews/project-home-delivered-light.png) shows collapsed results as plain text, including link labels and table cell text; expanded results retain their Markdown rendering.
- Seat rows are one line: the seat role, then the current task in muted text when there is one. A status dot only for a seat confirmed working.
- Agents manage the team, so the tree only displays it. The one manual team control is a seat's provider and model. Stopping work, for one seat or the whole team (Stop team), is a run control rather than team management, and is always allowed while something runs. Keep the same Stop controls available for background commands after the turn ends, until delivery or cancellation. The [menu bar status](previews/menu-bar-and-quit-hint-light.png) counts each working seat once, including seats with those commands.
- In [About and updates](previews/about-updates-light.png), Check for Updates refreshes an existing offer. [Try again](previews/about-update-failed-light.png) checks for the latest release before offering another download. On quit or update restart, wait for draft saves. If a save fails, offer to retry or quit anyway.
- The [quit hint](previews/menu-bar-and-quit-hint-light.png) asks for a second ⌘Q when idle. If work is active, the native confirmation says quitting interrupts it; Cancel leaves it running. Updates wait for work before restarting.
- The [routine editor](previews/routine-edit-light.png) keeps unsaved edits when visiting Settings. Leaving Routines hides its dialogs and notices; a project change clears the old project's delete confirmation.
- Unknown values (cost, count, status) show as unknown or loading, never as zero.

- Open Hull chat with ⌘⇧H. Use ⌘1–9 for active projects in sidebar order and ⌥⌘1–9 for seats in the selected project. ⌘K finds projects and current seats by name and shows their shortcuts. Archived projects have no numbers.
- Settings Back returns to the same seat chat and draft even if the roster changes. If that seat is gone, show Project Home and focus its content. The [seat chat](previews/transcript-bottom-edge-light.png) and [Settings](previews/settings-appearance-light.png) frames remain unchanged.

## Shared patterns

- **Context compaction:** In the existing [conversation](previews/transcript-bottom-edge-light.png) show a quiet “Compacting context…” status while the selected seat compacts. Manual compaction uses the existing Stop control; automatic compaction follows the running turn. Remove the status when compaction ends. A failure has no transcript line, so its shared composer toast wraps to show the complete provider reason; it stays visible until dismissed.

- In the [conversation composer](previews/transcript-bottom-edge-light.png), a newer database shows the update instruction inline and has no retry action.

- **Context usage** (composer): show the latest known usage and window in a solid popup on hover or keyboard focus. Keep it open while the pointer is over the trigger or popup; Escape closes it. Unknown values are explicit. If the last reading precedes the current response, label it as a previous response; clear it when the seat, conversation or model changes. On narrow windows keep the ring and place the details in the popup, constrained to the window.

Build with `crates/app/src/components/` and `theme.rs` tokens. Use the gpui-component widget when one exists.

- **Header:** title, optional status pill, one primary action, overflow. Muted metadata below; omit unknowns.
- **Title scale:** page screens (Inbox, Project Home, Routines) use `PAGE_TITLE_SIZE` at the page's left edge; chat screens (Hull, seat) use a `TITLE_SIZE` semibold title inside the centred chat column.
- **Status:** non-clickable pill with dot or spinner, short label, tooltip.
- **Messages:** user turns in bordered raised cards, assistant text on the background, tool and system detail compact and expandable.
- **Transcript status rows:** skill, tool-group and Thinking rows are 32 pt tall and sit flush, 32 pt from one collapsed row to the next, with no repeated outer padding; prose keeps its own spacing around them. Group successive calls in one run across Thinking headers until prose intervenes. Show the current action, failures and questions even when closed. Expand to reveal the Thinking disclosures in order before their calls (Tool groups and live shell, Thinking row).
- **Interrupted response** in the [conversation](previews/transcript-bottom-edge-light.png) uses the quiet status row. If the latest turn was interrupted, say how to continue in the composer. Keep just the interruption in history once a new turn starts. Never resend automatically.
- **Send failure:** use the existing [conversation](previews/transcript-bottom-edge-light.png) transcript failure treatment and composer notice. Keep the notice to a few words that name what failed and the action, so it fits the default width; the full error, including any path, stays in the transcript.
- **Queued messages** (Queued messages, Take back) use the seat report’s three-line preview. Show Next model call for steering and for teammate messages the running turn can read next, including a correction sent from a later sender turn. Show Queued for separate turns. Use quiet icons for disclosure, Steer (bent arrow), Interrupt and run next (skip forward) and Take back (undo). Show Interrupt only beside the first waiting message during a run and include its configured shortcut in the tooltip. Bound expanded text to a scrollable region. Steer sends a waiting user correction to the current turn at its next safe boundary. Keep Take back and Interrupt separate. In tiled chats every tile also lists its own waiting messages at the end of its transcript, with the sender, Queued or Next model call, and the same three-line preview, whichever tile is selected. These entries have no actions. Each leaves as its message joins the transcript above.
- **Seat messages** (Seat report, collapsed and expanded) lead with the sender’s path above the body: **Project / Pod / Seat**, or **Project / Seat** when the seat has no pod. The project is always the sender’s own. Long paths wrap. Put the shared down/up chevron at the trailing edge and reveal Copy beside it on hover or focus. Keep Show/Hide full message in the tooltip and include the sender in the accessible name. Keep the same text anchored while revealing the rest with the shared disclosure spring. Reverse from the current height and settle immediately with Reduce Motion.
- **Transcript scroll:** the list spans the whole pane, so wheel and trackpad scrolling work over the side margins as well as the text; content stays in a centred 720-point column and the navigator, composer and copy controls keep that alignment. The list ends in a short fade above the composer so text does not appear to vanish behind a blank strip, and the last line always rests clear of the composer (frame `Transcript · mid-scroll, full-pane scroll, bottom edge`).
- **Instruction warnings:** Show saved truncation warnings in the existing [conversation](previews/transcript-bottom-edge-light.png) message layout, with the affected source path. Keep internal system instructions hidden.
- **Transcript history:** Follow latest crosses saved pages to the real tail and keeps tool calls with their arriving results. Reading earlier history holds the reader’s anchor and shows unavailable history as unloaded, never as a running tool. The page control sits in the status row away from the chat overflow control.
- **Seat icon colours**: five tones, each with a different icon shape so colour is never the only cue. Each tone keeps at least 4.5:1 against the page, surface, hover and selected-row fills in both themes (lowest 4.69:1, orange on the light selected row): blue `#1D4ED8` / `#6EA8FF`, teal `#0A6F5C` / `#2DD4BF`, violet `#7E22CE` / `#B794F6`, orange `#A84300` / `#FB923C`, rose `#BC1268` / `#F472B6`. The `color/seat-symbol-*` variables are the design source. `seat_tones` in `crates/app/src/theme.rs` matches them.
- **Activity stretches**: Thinking and tool calls between two pieces of prose, or between prose and the user's next message, share one row. Collapsed it reads like "Thought, ran 6 commands, read 3 files"; while running it shows the current action with a count such as "4 done, 1 failed". A failure or denial never adds a row: the row turns red up front ("1 failed · …"), and expanding it lists every call in order, with Thinking, Failed and Denied rows in place. One row, one focus stop; Return or Space toggles it, and expanding keeps the scroll position. The title truncates at narrow widths.
- **Seat header** (Seat header > Usage, then circular button group): omit the entire usage label and its space in both plan states. The breadcrumb fills the space up to the pull request and right-aligned actions. Keep context and cache details in the composer.
- **Seat pull request** (Seat header > Pull request): a quiet, borderless chip between the breadcrumb and the action buttons shows the pull request for the branch the seat's checkout is on: icon in the state tone (Open green, Draft faint, Merged violet, Closed error), `#number`, the title truncated to about 200 pt (left to the tooltip in a window under 960 pt, so the seat name stays readable), the state word, and Checks failing or Changes requested in the error colour only when true. The tooltip and accessible name give the full title, branch, state, review and check counts. Click or Return opens it on GitHub (HTTP(S) only); it is read-only, with no create, review or merge. **No pull request** is a quiet non-interactive label. **GitHub unavailable** (`gh` missing, signed out, offline or timed out) is a muted button whose tooltip gives the reason and the fix; Click or Return checks again. A detached checkout, a folder outside Git or a repository with no GitHub remote shows nothing. It loads when the seat opens or is returned to, when a turn ends and when the unavailable button is pressed, never on a timer. Switching seats clears the chip first, and a result for an earlier seat or visit is dropped, so another seat’s pull request is never shown as current. Tab reaches it before the work-plan trigger.
- **Instructions editors** follow the [Settings > Instructions frame](previews/settings-instructions-light.png). Tab and Shift-Tab move focus. A failed read keeps editing disabled and offers Retry in the seat dialog or Reload in Settings. A failed save keeps the draft. Clear removes only the seat override. Settings checks for external changes before saving.
- **Project instructions** (project menu, under Rename) reuse the seat instructions dialog. The caption line shows the project name and source file: the root AGENTS.md, or CLAUDE.md when that is the active source. With neither, the dialog is empty and Save reads Create AGENTS.md. If the file changed on disk, the dialog warns, keeps the draft, and the primary button reads Overwrite beside Reload file. Cancel leaves the file untouched. Seat and nested instructions stay separate.
- **Composer** (Chat & transcript, conversation) keeps its neutral glass surface and legible controls when the window becomes inactive. The Hull chat gradient stays on the outline and the glow outside the card.
- **Open recipient** (Chat & transcript, grouped tool calls) opens the seat named by a successful message, even for older receipts without a project. Back restores the sending conversation. A missing seat leaves the sender open with a notice.
- **Images in chat** (Images in chat): an image in a message, whether attached, returned by a tool or shown as a local file in an image-only Markdown paragraph, sits in the message at up to 320 × 240 pt with its proportions, the shared border and `SURFACE_RADIUS`. Remote images are not fetched. Adjacent images in an image-only paragraph wrap as independently focusable thumbnails, even when they repeat the same file. Each tool image appears without a “Saved image” label. Every such image, sent or shown, is one focusable thumbnail named "Open image" (with its alt text when it has one) in the Tab order with the shared focus ring; click, Return or Space opens it over the window below the title bar on the strong scrim, fitted with 64 pt margins, its pixel size under it and the shared close button top right. Escape, the close button or a click on the scrim closes it and returns focus to the image; the chat's scroll position and draft are untouched. The full-size image is held only while it is open. A linked image opens its link instead, and an image flowed inside a line of text is drawn inline without a keyboard stop.
- **Buttons:** one high-contrast primary per screen, bordered secondary, ghost icons with tooltips, danger style for destructive.
- **Radius:** `CONTROL_RADIUS` for controls, `SURFACE_RADIUS` for cards and dialogs, `COMPOSER_RADIUS` (12) for the composer only, square full-width interactive rows, full round pills. No one-off radii or raw colours.
- **Upgrade notice:** reuse the shared startup toast to tell the user when a removed seat turn limit affects saved work.
- **Skill install notice:** reuse the shared active-window `Feedback / Toast` treatment to show the exact destination before Hull writes a verified GitHub skill. Long destinations wrap to their full height—never ellipsize or clamp them—and must be wholly visible before the write; the narrow long-path precedent is `13 · Settings / Skills → Agent installation → Skills / Agent install · transcript statuses · narrow dark`. It stays with the window when a seat selection changes; a hidden or closed window cancels the install before writing.
- **Portable import notice:** the shared toast with the result; a failed import adds "Choose another folder".
- **Wording:** the user's work and next action. No scheduler, store or runtime internals in labels. The only nouns are project, seat, work, question and model: never route, scope, queue, driver or executor.

## Screens

| Screen | Job | Spec | Keys | References |
|---|---|---|---|---|
| Launch | Pick up where I left off | Hull chat first, then the last valid screen | Cmd-K, Cmd-N | Gemini home, Perplexity home |
| Sidebar | Go anywhere, see what needs me | [sidebar](screens/sidebar.md) | arrows, Enter | Writer agents, Gorgias overview |
| Project home | What is stuck here | [project-home](screens/project-home.md) | Cmd-N | Braintrust, Plain overview |
| Seat view | Watch a seat and talk to it | [seat-view](screens/seat-view.md) | Enter sends | Cursor chat, Devin chat, Manus asks |
| Hull | Get things done across projects | [hull](screens/hull.md) | Enter sends | Cursor chat, Langdock chat, Gemini home |
| Inbox | Answer what blocks the team | [inbox](screens/inbox.md) | Enter, R, H, J/K, Cmd-I | Asana Inbox, ClickUp asks |
| Lead chat | Give work and request schedules | [seat view](screens/seat-view.md) | Cmd-N | Gemini home, Perplexity home |
| Away briefing | What happened while I was gone | [away](screens/away.md) | review, open | Plane Inbox, Plain overview |
| Routines | Run this every morning | [routines](screens/routines.md) | Run now, Pause, Edit | ClickUp Inbox, Writer agents |
| Settings > Learned | What does Hull think I want | [learned](screens/learned.md) | update, forget | Braintrust overview |
| Settings > Skills | Manage reusable instructions and discover public GitHub skills | [skills](screens/skills.md) | filter, inspect, enable, discover | Gorgias overview, Writer agent list |
| Settings | Providers, learned profile, shortcuts, input | [settings-shortcuts](screens/settings-shortcuts.md) | edit in place | Gorgias overview |
| Settings > Providers | Subscription sign-in and status, and the target list for adding providers | [settings-providers-current](screens/settings-providers-current.md) | connect, disconnect, add provider (target) | Gorgias overview |
| Settings > MCP | Manage app-wide servers; status is last recorded, not live health | [settings-mcp](screens/settings-mcp.md) | add, edit, enable, remove | Gorgias overview |
| Settings > Hooks | Which hooks are active in this project and where they come from | [settings-hooks](screens/settings-hooks.md) | open source file | Gorgias overview |
| Palette | Find a command from the keyboard | [palette](screens/palette.md) | Cmd-K, arrows, Esc | Perplexity home |
| No project | Open a folder | [no-project](screens/no-project.md) | Cmd-O | Gemini home |

Project menu › Secrets uses the existing light and dark Secrets frames. `Remove old search key` is an explicit quiet action. On success, replace that same row with `Old search key removed.` for the rest of the open dialog; it disappears when the dialog closes. On failure, leave the action available and show the Keychain error.

Reference files are `references/mobbin/NN-name.webp`; the README there indexes them.

## Desktop references

Native window captures stored losslessly in `references/desktop/`. Claude Code and t3code were captured on 2026-11-10; ChatGPT on 2026-11-11. Read the visible state, not just the app name.

- [Claude Code desktop home](references/desktop/01-claude-code-home.webp): new-session environment chooser and composer, with a sign-in-again gate. Use for composer placement and empty-state hierarchy, not conversation or tool-result design. No message was sent or session imported.
- [t3code conversation](references/desktop/02-t3code-conversation.webp): existing running thread, activity rows, delegation cards, composer, thread sidebar and workspace details. Captured read-only; the Hull project text is inside t3code, not the Hull app.
- [ChatGPT desktop home](references/desktop/03-chatgpt-home.webp): native new-work surface with a centred composer, model and voice controls, and secondary project/file actions. The left sidebar is cropped to exclude unrelated private history. The existing unsent draft was not changed or sent. Use for empty-state hierarchy and composer density, not conversation or tool-result design.

These are learn-only visual references, not authority or feature requirements. Claude's sign-in-gated home and ChatGPT's home do not supply conversation references; use t3code and the Mobbin chat captures for those states.

## Cut

- Missions in the sidebar (pods are shown as labels), pod counts or pod rows you can select, bare ages ("3h"), "held" (say "2 messages waiting"), fixture seats in a real build, Inbox without a count, duplicate Needs-you lists or badges below the project row.
- Conversational voice is not designed yet. It will be a mode of the Hull conversation and needs its own spec first.
