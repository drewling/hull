# Hull designs

Open [product.figcraft](product.figcraft) or [website.figcraft](website.figcraft) in FigCraft. The files on `main` are the approved designs. Each contains editable layers, components, image assets and the original comment threads. The [app map](ia.md) describes the product flows.

The [logo design](../../assets/icon/logo.figcraft) and [Icon Composer project](../../assets/icon/Hull.icon) live together. The sidebar, welcome screen and macOS menu bar use the icon’s SVG. In the menu bar, use the frame 02 mark as a monochrome template and show the working seat count beside it while busy. Export the logo lettering and mark from frame 02 for the website and guide, using the guide’s text colour for the lettering. Keep the About image, site icon, favicons and social preview in sync with these sources.

Start at the top left of each screen page. Follow a task down its column. Related tasks and exceptional states sit to the right. On **05 · Chat & transcript**, start with the [conversation](previews/transcript-bottom-edge-light.png), then inspect incoming and queued messages, tool groups and Thinking, or rewind and error cases in the next three columns.

When a state changes only timing, focus or a transition, describe it in [the interaction notes](ia.md) or [motion](motion.md). Reuse the existing frame for each distinct layout. Keep examples of a control beside the task that uses it, with matching light and dark examples together.

| Design | Review in GitHub |
| --- | --- |
| Product | [Inbox in light mode](previews/inbox-light.png) · [Dark mode](previews/inbox-dark.png) |
| Project home > Stop team and pods | [Light mode](previews/stop-team-pods-light.png) · [Dark mode](previews/stop-team-pods-dark.png) |
| Composer > Effort menu | [Light mode](previews/effort-menu-levels-light.png) · [Dark mode](previews/effort-menu-levels-dark.png) |
| Composer > Speed menu (only for a model the account offers a faster tier) | [Light mode](previews/speed-menu-light.png) · [Dark mode](previews/speed-menu-dark.png) |
| Away is on (floating badge, Settings only) | [Light mode](previews/away-on-light.png) · [Dark mode](previews/away-on-dark.png) · Narrow: [Light](previews/away-on-narrow-light.png) · [Dark](previews/away-on-narrow-dark.png) |
| Several attached files | [Light mode](previews/several-attachments-light.png) · [Dark mode](previews/several-attachments-dark.png) · [Narrow, wrapping](previews/several-attachments-narrow.png) |
| Settings > Web search | [Light mode](previews/settings-tools-light.png) · [Dark mode](previews/settings-tools-dark.png); one group, each service with its icon, what a key adds and Add key. |
| Settings > Appearance | [Light mode](previews/settings-appearance-light.png) · [Dark mode](previews/settings-appearance-dark.png) |
| Settings > General (Messages, Dictation, This Mac) | [Light mode](previews/settings-voice-busy-light.png) · [Dark mode](previews/settings-voice-busy-dark.png) |
| Settings > Instructions | Edit: [Light](previews/settings-instructions-light.png) · [Dark](previews/settings-instructions-dark.png) · Advanced, with an unused edit: [Light](previews/settings-instructions-advanced-light.png) · [Dark](previews/settings-instructions-advanced-dark.png) · What a seat receives: [Light](previews/settings-instructions-seat-light.png) · [Dark](previews/settings-instructions-seat-dark.png) |
| About and updates | Up to date: [Light](previews/about-current-light.png) · [Dark](previews/about-current-dark.png) · Update available: [Light](previews/about-updates-light.png) · [Dark](previews/about-updates-dark.png) · Update failed: [Light](previews/about-update-failed-light.png) · [Dark](previews/about-update-failed-dark.png) |
| Sidebar footer > Briefing visible, with the × Clear briefing button | [Light mode](previews/sidebar-footer-briefing-light.png) · [Dark mode](previews/sidebar-footer-briefing-dark.png) |
| Sidebar footer > Briefing hidden | [Light mode](previews/sidebar-footer-no-briefing-light.png) · [Dark mode](previews/sidebar-footer-no-briefing-dark.png) |
| Sidebar plan usage (rows, popups and every state) | [Light](previews/plan-usage-light.png) · [Dark](previews/plan-usage-dark.png) |
| About > Update downloading, size known | [Light mode](previews/about-downloading-light.png) · [Dark mode](previews/about-downloading-dark.png) |
| About > Update downloading, size unknown | [Light mode](previews/about-downloading-unknown-light.png) · [Dark mode](previews/about-downloading-unknown-dark.png) |
| Project menu > Delete project, active project | [Light mode](previews/project-menu-active-delete-light.png) · [Dark mode](previews/project-menu-active-delete-dark.png) |
| Project menu > Delete project, archived project | [Light mode](previews/project-menu-archived-delete-light.png) · [Dark mode](previews/project-menu-archived-delete-dark.png) |
| Project > Delete from Hull confirmation | [Light mode](previews/project-delete-confirm-light.png) · [Dark mode](previews/project-delete-confirm-dark.png) |
| Composer > Context meter (between Dictate and Send in Hull chat and seat chats: unknown, known, confirmed zero, warning, narrow) | [Light](previews/context-meter-light.png) · [Dark](previews/context-meter-dark.png) |
| Composer > Pasted image | [Light mode](previews/composer-pasted-image-light.png) · [Dark mode](previews/composer-pasted-image-dark.png) |
| Transcript > Image in a message, a Markdown image in a reply with keyboard focus, and the lightbox | Inline: [Light](previews/chat-image-inline-light.png) · [Dark](previews/chat-image-inline-dark.png) · Lightbox: [Light](previews/chat-image-lightbox-light.png) · [Dark](previews/chat-image-lightbox-dark.png) |
| Transcript > Message time on hover | [Light mode](previews/message-hover-timestamp-light.png) · [Dark mode](previews/message-hover-timestamp-dark.png) |
| Seat chat > Queued message with Take back | [Light mode](previews/seat-queued-take-back-light.png) · [Dark mode](previews/seat-queued-take-back-dark.png) |
| Seat chat > Message taken back, draft kept | [Light mode](previews/seat-take-back-draft-light.png) · [Dark mode](previews/seat-take-back-draft-dark.png) |
| Seat chat > Queued message already picked up (remove each claimed row, including replies consumed together in Hull chat. Keep other waiting rows in order) | [Light mode](previews/seat-queued-picked-up-light.png) · [Dark mode](previews/seat-queued-picked-up-dark.png) |
| Seat chat > Terminal panel | [Light mode](previews/seat-terminal-panel-light.png) · [Dark mode](previews/seat-terminal-panel-dark.png) |
| Seat chat > Tiled team chats | [Light mode](previews/seat-tiled-light.png) · [Dark mode](previews/seat-tiled-dark.png) · [Scrolled, lead offscreen](previews/seat-tiled-scrolled-lead-offscreen-light.png) · [Toggle in single view, tooltip with ⇧⌘T](previews/seat-tile-toggle-single-view-light.png) |
| Command palette > Open Terminal in seat folder | [Light mode](previews/palette-open-terminal-light.png) · [Dark mode](previews/palette-open-terminal-dark.png) |
| Command palette > Toggle tiled chats (⇧⌘T) | [Light mode](previews/palette-toggle-tiled-light.png) · [Dark mode](previews/palette-toggle-tiled-dark.png) |
| Seat chat > Terminal tabs (compact Default tabs, the selected one filled; New terminal, close, folder path) | [Light mode](previews/seat-terminal-tabs-light.png) · [Dark mode](previews/seat-terminal-tabs-dark.png) · [Narrow, overflowing tabs](previews/seat-terminal-tabs-narrow-light.png) |
| Seat chat > Resize seat tiles (the grid fits the window by default; ⌘-scroll anywhere over it, or ⌥⇧← / ⌥⇧→ on a focused tile, narrows or widens every column together by whole columns, keeping the column under the pointer still; tiles are separated by faint 1 px seams in the shared subtle border colour, each drawn once between adjacent tiles, never around the outside of the grid, through unused space or over the selection ring; there is no draggable divider. Each hover handle starts resizing its own tile immediately and does not select that tile.) | Handles on hover: [Light](previews/seat-tile-resize-hover-light.png) · [Dark](previews/seat-tile-resize-hover-dark.png) · [Dragging, snapped drop outline](previews/seat-tile-resize-drag-light.png) · [Resulting shapes](previews/seat-tile-shapes-light.png) |
| Settings > MCP > Add URL server | [Light mode](previews/mcp-add-server-url-light.png) · [Dark mode](previews/mcp-add-server-url-dark.png) |
| Settings > MCP > Row actions (toggle, Test, trash, Sign in) | [Light mode](previews/mcp-row-actions-light.png) · [Dark mode](previews/mcp-row-actions-dark.png) |
| Settings > MCP > Hull MCP server switch | Off: [Light](previews/mcp-hull-server-off-light.png) · [Dark](previews/mcp-hull-server-off-dark.png) · On with client configuration: [Light](previews/mcp-hull-server-on-light.png) · [Dark](previews/mcp-hull-server-on-dark.png) · Copied: [Light](previews/mcp-hull-server-copied-light.png) · [Dark](previews/mcp-hull-server-copied-dark.png) |
| Transcript > Rewind to here | Hover on a message: [Light](previews/message-rewind-hover-user-light.png) · [Dark](previews/message-rewind-hover-user-dark.png) · Hover on an agent reply: [Light](previews/message-rewind-hover-reply-light.png) · [Dark](previews/message-rewind-hover-reply-dark.png) · Confirm on a message: [Light](previews/message-rewind-confirm-user-light.png) · [Dark](previews/message-rewind-confirm-user-dark.png) · Confirm on an agent reply: [Light](previews/message-rewind-confirm-reply-light.png) · [Dark](previews/message-rewind-confirm-reply-dark.png) |
| Routines > Open conversation from a failed run | [With result, light](previews/routine-last-run-conversation-light.png) · [Dark](previews/routine-last-run-conversation-dark.png) · No result: [Light](previews/routine-last-run-no-result-light.png) · [Dark](previews/routine-last-run-no-result-dark.png) |
| Routines > New or edit a routine | New: [Light](previews/routine-new-light.png) · [Dark](previews/routine-new-dark.png) · Edit: [Light](previews/routine-edit-light.png) · [Dark](previews/routine-edit-dark.png) |
| Routines > Repeats and ends ([rules](screens/routines.md#repeats-and-ends): every N minutes to months, Ends Never, after N runs or on a date, one card, progress, run history) | Run limit: [Light](previews/routine-interval-count-light.png) · [Dark](previews/routine-interval-count-dark.png) · End time: [Light](previews/routine-interval-end-light.png) · [Dark](previews/routine-interval-end-dark.png) · Cards and history: [Light](previews/routine-interval-history-light.png) · [Dark](previews/routine-interval-history-dark.png) · Menu: [Light](previews/routine-interval-menu-light.png) · [Dark](previews/routine-interval-menu-dark.png) |
| Transcript > Final run notice (use the existing failure treatment once per failed, interrupted or stopped run, even with no visible reply) | [With result](previews/routine-last-run-conversation-light.png) · [No result](previews/routine-last-run-no-result-light.png) |
| Composer > @ file mention | Suggestions: [Light](previews/file-mention-suggestions-light.png) · [Dark](previews/file-mention-suggestions-dark.png) · Sent: [Light](previews/file-mention-sent-light.png) · [Dark](previews/file-mention-sent-dark.png) |
| Project home > Missions | Needs attention: [Wide light](previews/project-home-missions-attention-wide-light.png) · [Wide dark](previews/project-home-missions-attention-wide-dark.png) · [Narrow light](previews/project-home-missions-attention-narrow-light.png) · [Narrow dark](previews/project-home-missions-attention-narrow-dark.png) · Idle: [Wide light](previews/project-home-missions-idle-wide-light.png) · [Wide dark](previews/project-home-missions-idle-wide-dark.png) · [Narrow light](previews/project-home-missions-idle-narrow-light.png) · Delete confirmation: [Light](previews/project-home-mission-delete-light.png) |
| Project home > A delivered result | [Light mode](previews/project-home-result-light.png) · [Dark mode](previews/project-home-result-dark.png) |
| Settings > Hooks | [Light mode](previews/settings-hooks-light.png) · [Dark mode](previews/settings-hooks-dark.png) · Invalid file: [Light](previews/settings-hooks-invalid-file-light.png) · Empty: [Light](previews/settings-hooks-empty-light.png) |
| Skill page and updates | Detail: [Available](previews/skill-update-available-light.png) · [Dark](previews/skill-update-available-dark.png) · [Changes](previews/skill-update-changes-light.png) · [Local changes](previews/skill-update-local-changes-light.png) · [Whole page, up to date](previews/skill-update-up-to-date-light.png) · [Check failed](previews/skill-update-check-failed-light.png) · [List](previews/skills-list-update-available-light.png) |
| Transcript > Grouped tool calls (one row per uninterrupted stretch of Thinking and tool calls; a failure or denial shows in that row, not as a separate row) | Working: [Light](previews/tool-group-working-light.png) · [Dark](previews/tool-group-working-dark.png) · Finished: [Light](previews/tool-group-finished-light.png) · [Dark](previews/tool-group-finished-dark.png) · Expanded with live shell output: [Light](previews/tool-group-expanded-light.png) · [Dark](previews/tool-group-expanded-dark.png) · Narrow 440: [Light](previews/tool-group-finished-narrow-light.png) · [Dark](previews/tool-group-finished-narrow-dark.png) · Row states (rest, hover, pressed, open, keyboard focus, failed, denied): [Light](previews/activity-row-states-light.png) · [Dark](previews/activity-row-states-dark.png) |
| Transcript > Web search, expanded (each result: its title, a link only when safe to open, then its domain and snippet; the domain stands in for a missing title; one “Searched with” line ends the list) | [Light](previews/web-search-results-light.png) · [Dark](previews/web-search-results-dark.png) |
| Shell edges and the turn rail (the expanded sidebar has no right-hand divider; the first turn mark sits 16 pt from the chat pane’s left and top, below the title strip only where window controls reach over the rail) | [Turn rail motion](previews/transcript-navigator-motion.png) |
| Transcript > Loading older history (the existing full-width “Loading older transcript” overlay appears only after 600 ms; quicker loads show nothing, it never moves the transcript, and errors and Retry are unchanged) | [Scrolled transcript](previews/transcript-bottom-edge-light.png) |
| Transcript > Turn rail jumps (click or Enter glides to an earlier turn as it does to a later one; Reduce Motion lands at once) | [Turn rail motion](previews/transcript-navigator-motion.png) |
| Transcript > Thinking row | Collapsed: [Light](previews/thinking-collapsed-light.png) · [Dark](previews/thinking-collapsed-dark.png) · Expanded: [Light](previews/thinking-expanded-light.png) · [Dark](previews/thinking-expanded-dark.png) |
| Transcript > Quiet shell command running | [Light mode](previews/shell-running-quiet-light.png) · [Dark mode](previews/shell-running-quiet-dark.png) |
| Settings > Shortcuts > Global Quick Entry shortcut (on, recording, off, registration failed) | [Light mode](previews/shortcuts-global-quick-entry-light.png) · [Dark mode](previews/shortcuts-global-quick-entry-dark.png) |
| Quick Entry > Nothing selected | [Light mode](previews/quick-entry-nothing-selected-light.png) |
| Seat chat > Saved work plan | [Open](previews/plan-open-light.png) · [Dark](previews/plan-open-dark.png) · [Long step](previews/plan-long-light.png) · [Compact](previews/plan-compact-dark.png) · [Scroll](previews/plan-scroll-light.png) · [Scroll error](previews/plan-scroll-error-dark.png) · [States](previews/plan-reference-light.png) |
| Seat header > Usage, then circular button group (omit usage per [interaction notes](ia.md)) | With work plan: [Light](previews/seat-header-usage-actions-plan-light.png) · [Dark](previews/seat-header-usage-actions-plan-dark.png) · No work plan: [Light](previews/seat-header-usage-actions-no-plan-light.png) · [Dark](previews/seat-header-usage-actions-no-plan-dark.png) |
| Seat header > Uncommitted changes and pull request for the open checkout | Found, open with a failing check: [Light](previews/seat-header-pull-request-open-light.png) · [Dark](previews/seat-header-pull-request-open-dark.png) · Merged: [Light](previews/seat-header-pull-request-merged-light.png) · [Dark](previews/seat-header-pull-request-merged-dark.png) |
| Seat chat > Messages from other seats, collapsed and expanded | [Light](previews/seat-message-light.png) · [Dark](previews/seat-message-dark.png) |
| File viewer > Git changes, tree markers and all changes from an open file | [Light](previews/file-viewer-git-light.png) · [Dark](previews/file-viewer-git-dark.png) |
| File viewer > All changes beside the changed files list, and a clean checkout | [Light](previews/changed-files-light.png) · [Dark](previews/changed-files-dark.png) · Clean: [Light](previews/changed-files-clean-light.png) · [Dark](previews/changed-files-clean-dark.png) |
| File viewer > Large text file with line pager | [Light](previews/file-viewer-large-text-light.png) · [Dark](previews/file-viewer-large-text-dark.png) |
| File viewer > Circular header controls, Project files selected | [Light mode](previews/file-viewer-circular-controls-light.png) · [Dark mode](previews/file-viewer-circular-controls-dark.png) · Chat header, viewer closed (Project files button before the tile button): [Light](previews/file-viewer-top-bar-folder-shown-light.png) · [Dark](previews/file-viewer-top-bar-folder-shown-dark.png) · Viewer open (button hidden): [Light](previews/file-viewer-top-bar-folder-hidden-light.png) · [Dark](previews/file-viewer-top-bar-folder-hidden-dark.png) |
| File viewer / Project files > Shared file menu (tree file, folder, project root, open file, text selection) | Tree file: [Light](previews/file-context-tree-file-light.png) · [Dark](previews/file-context-tree-file-dark.png) · Folder: [Light](previews/file-context-tree-folder-light.png) · [Dark](previews/file-context-tree-folder-dark.png) · Project root: [Light](previews/file-context-tree-project-root-light.png) · [Dark](previews/file-context-tree-project-root-dark.png) · Source selection: [Light](previews/file-context-viewer-selection-light.png) · [Dark](previews/file-context-viewer-selection-dark.png) · Viewer path: [Light](previews/file-context-viewer-image-light.png) · [Dark](previews/file-context-viewer-image-dark.png) |
| Quick Entry > Dictation error with draft kept | [Light mode](previews/quick-entry-dictation-error-light.png) · [Dark mode](previews/quick-entry-dictation-error-dark.png) |
| Settings > Providers (Connected rows, New seats; 1280 and 760) | [Light mode](previews/settings-providers-new-seats-light.png) · [Dark mode](previews/settings-providers-new-seats-dark.png) |
| Settings > Providers > Add provider | [Light mode](previews/providers-add-light.png) |
| Settings > Providers > One account’s page (models, older models, Disconnect) | [Light mode](previews/settings-provider-account-light.png) · [Dark mode](previews/settings-provider-account-dark.png) |
| Sidebar project menu > Add Folder… and Remove Folder from Project ▸ (added folders only) | [Light mode](previews/project-menu-add-folder-light.png) · [Dark mode](previews/project-menu-add-folder-dark.png) |
| Project menu > Secrets (environment variables) | [Light](previews/project-secrets-light.png) · [Dark](previews/project-secrets-dark.png) |
| Project menu > Project instructions (editor for the root AGENTS.md or CLAUDE.md) | [Light](previews/project-instructions-light.png) · [Dark](previews/project-instructions-dark.png) · Changed on disk: [Light](previews/project-instructions-changed-light.png) · No file yet: [Light](previews/project-instructions-new-file-light.png) · Menu entry: [Light](previews/project-menu-add-folder-light.png) · [Dark](previews/project-menu-add-folder-dark.png) |
| Transcript > Mid-scroll with full-pane scroll indicator and bottom edge fade above the composer | [Light mode](previews/transcript-bottom-edge-light.png) · [Dark mode](previews/transcript-bottom-edge-dark.png) |
| Menu bar status item and Quit hint | [Seats working, all idle, first ⌘Q](previews/menu-bar-and-quit-hint-light.png) |
| App menu bar > Hull and View menus (Zoom, Install Command Line Tool) | [Hull menu](previews/app-menu-hull-light.png) · [View menu](previews/app-menu-view-light.png) |
| Public demo states (README, website poster, reduced-motion still and videos) | [1 Builder](previews/public-demo-1-builder.png) · [2 Away briefing](previews/public-demo-2-away.png) · [3 Inbox question](previews/public-demo-3-inbox.png) · [4 Answer chosen](previews/public-demo-4-chosen.png) · [5 Answer recorded](previews/public-demo-5-answered.png) · [6 Palette](previews/public-demo-6-palette.png) · [7 Hull delegates](previews/public-demo-7-delegation.png) · [8 Builder, narrow 440 px](previews/public-demo-8-builder-narrow.png) for phones.  `scripts/ui-capture/demo-assets.sh` exports these at 2x and refuses any transparent pixel. |
| Android study: Inbox → question → answer → back ([spec](screens/android-study.md); page 22; needs Roboto installed to export) | Inbox: [Light](previews/android-study-1-inbox-light.png) · [Dark](previews/android-study-1-inbox-dark.png) · Opening: [Light](previews/android-study-2-opening-light.png) · [Dark](previews/android-study-2-opening-dark.png) · Question: [Light](previews/android-study-3-question-light.png) · [Dark](previews/android-study-3-question-dark.png) · Armed: [Light](previews/android-study-4-armed-light.png) · [Dark](previews/android-study-4-armed-dark.png) · Writing: [Light](previews/android-study-5-writing-light.png) · [Dark](previews/android-study-5-writing-dark.png) · Sent: [Light](previews/android-study-6-sent-light.png) · [Dark](previews/android-study-6-sent-dark.png) · Returned: [Light](previews/android-study-7-returned-light.png) · [Dark](previews/android-study-7-returned-dark.png) · Long: [Light](previews/android-study-8-long-light.png) · [Dark](previews/android-study-8-long-dark.png) |
| Website | [Desktop](previews/website-desktop.png) · [Mobile](previews/website-mobile.png) · Changelog: [Desktop](previews/changelog-desktop.png) · [Mobile](previews/changelog-mobile.png) |

## Choose and place the design

**Choose the control before styling it.** What is the user choosing, how many real values exist, and what happens after selection? Start with the nearest established control. For a few named choices, try the existing selector or directly selectable options first. Use a slider when position on a scale helps the user decide. Check the longest real value, the narrowest supported width and what happens when saving fails. If the proposed control needs explanatory text to explain how to operate it, reconsider the control.

**Keep one current design for each state.** Edit the existing master or frame in place. Put new states beside their siblings and make the current default easy to find. Use instances across themes and widths. Keep distinct states when they change a decision, layout or interaction. Preserve IDs, comments and references. If an older alternative must remain, identify its purpose. Inspect the surrounding section at page scale after layout and merge. `scripts/check-design` also fails when top-level sections on a numbered page newly overlap, because exporting a frame ignores where its section sits; an intentional overlay goes in [layout-baseline.tsv](layout-baseline.tsv) with its reason.

**Find the owner of the behavior.** For matching controls, trace who decides what is selected, enabled, activated and dismissed. Mouse, keyboard and accessibility actions should reach the same decision. Reuse the smallest existing component or operation that owns that decision. If two layouts need different views, share the behavior without forcing one layout into the other. Apply the existing two-caller rule and remove the superseded path. A common color or radius alone is insufficient.

**Sidebar plan usage.** Frames `Plan usage · light` and `· dark`. One 28 pt row per connected Claude or ChatGPT account, above the footer hairline (8 pt section padding, 2 pt gap; no section when no account is connected): provider mark, “Claude · 18% left” from the window with the least left, and a 32×3 pt meter of what is left (24 pt in the 220 pt sidebar). Normal is `color/text` with a `color/text-muted` meter; 20% or less is `color/status-waiting`; 0% is `color/status-error` with an empty track. A failed read keeps the figures in `color/text-muted` with a `color/text-faint` meter. With no reading the row says “unavailable”, and before the first read “checking…”, both muted with no meter and never 0%. The 48 pt rail shows the mark with a 16 pt meter centred under it. Hover or keyboard focus (the ring, no fill) opens the popup beside the row, bottom edges aligned, without moving the sidebar; Esc or leaving closes it. The row’s accessibility label carries provider, percent or state, and the failure reason. The popup follows the context meter’s: 284 pt, `color/surface`, `color/border`, 8 pt radius, 16 pt padding, 12 pt between blocks, height to content. It shows provider, plan name when reported (ChatGPT only), then per window its name and percent left, a 4 pt meter below, and “Resets 4:30 PM” (with the weekday when not today; omitted when unknown or already past); then any reason line and “Last checked 2:41 PM”. Reasons: “Sign in again in Settings > Providers.”, “The provider asked Hull to wait.”, “The provider didn’t report usage.” Never reported figures are never invented, including after a reset passes. No OpenRouter line.

**Away waiting questions.** The existing shared question row under Waiting is the only listing of an open question in the briefing: once per question, the whole row opens it, and clearing the briefing is not withdrawal ([Away briefing](screens/away.md)).

**One dropdown.** A list of choices or commands opens as the kit's `PopupMenu`, from `select_trigger` or the control that owns it: check at the row's end, small group headings, open on the chosen item, and a fade over a row cut by either edge of a scrolled list (frames `Composer > Effort menu` and `Settings > Instructions > Prompt menu`). `composer_menu_shell` is only for panels a list of items cannot draw: model search, the project switcher and command suggestions.

## Edit a branch copy

Use FigCraft’s bundled CLI. These commands were tested with 0.20.0 on macOS. Run them from the repo root. Use the design’s fonts on the machine doing the export. Check `missingFonts` in the file info before judging text wrapping.

```sh
fc=/Applications/FigCraft.app/Contents/MacOS/figcraft-cli
design=docs/design/product.figcraft
review=$(mktemp -d)
"$fc" info --json "$design"
"$fc" commands
```

Pick the existing page, component or frame you intend to change. Read any comments anchored there. Keep the existing page order and frame names. For a master component change, find instances in the affected screens and review those too.

For a headless edit, put the FigCraft commands in a JSON array in `changes.json`. Each entry has a `command` and `params`. For example, `{"command":"text.set","params":{"id":98784256770,"characters":"Inbox"}}` targets the Inbox heading in the dark frame. Use the IDs from your branch. Run the commands into a separate file so you can compare the result before replacing the source.

```sh
"$fc" run --strict --in "$design" --out "$review/edited.figcraft" changes.json
frame=98784256750
"$fc" export "$design" --node "$frame" --out "$review/before.png"
"$fc" export "$review/edited.figcraft" --node "$frame" --out "$review/after.png"
```

Open both images at the same scale. Check the whole frame for clipping, spacing and type, then check the affected themes, states or breakpoints. Once satisfied, copy the edited native file over the branch copy. For a live review, start from that same branch revision, save the session’s result separately, and use the same before/after check.

## When two branches edit the same design

Before updating either branch, record the original design commit and the current main commit in the PR. Keep the replayable commands on the PR branch or attach them to the PR. Another contributor must be able to recover both original files and repeat the edit.

- For a shared live document, use FigCraft branches (`branch.create`). Read `branch.review`, resolve conflicts, then `branch.merge` and save the combined document.
- For independent Git copies, fetch main and start from its native file. Replay the incoming commands or recreate the hand edits there. Existing IDs can identify the same layer across branches, but two branches can allocate the same new ID to different layers or comments. Locate each target by its page, parent and name, then use the IDs allocated in the combined file for component instances and comment anchors.
- Compare the saved result with **both original commits**. Check each changed page and frame, its light/dark variants, component instances and their masters, and affected comment threads including resolved threads and replies. Record the page and frame names, any IDs that changed, and any intentional removals in the PR. FigCraft's `diff` compares counts and can miss a replaced page or a retargeted instance.
- Incorporate the checked version of main into the Git branch. Immediately before merging, fetch main again and run `scripts/pre-push`. If both sides moved the same native file, the check stops so you can repeat the reconciliation. Never select one binary wholesale to resolve the conflict.

## Keep history in Git

The desktop app can embed version snapshots inside a native file. FigCraft 0.20.0 exposes an app-wide autosave preference. It has no documented per-file history switch. After a desktop or live save, write a clean copy with the bundled CLI, verify it, then copy it into the branch.

```sh
"$fc" convert "$review/edited.figcraft" "$review/current.figcraft" --strict
"$fc" diff "$review/edited.figcraft" "$review/current.figcraft"
```

The conversion keeps the current design and comments and omits the embedded snapshots. `diff` compares counts. Use frame exports to check appearance.

## Review a design PR

**Try to break the change.** Choose the most likely failure for this interaction. For movement, inspect both directions, the midpoint, reversal and Reduce Motion using [motion.md](motion.md). For menus, arrow to one row, hover another and press Return. For results, try the same real file reference in chat and Delivered. For edits, try a failed save and retry. Check the relevant sibling after changing a shared component. Use a short recording when a still cannot demonstrate the result. If the design itself produces a poor outcome, correct it at the source before shipping.

**Keep the PR short.** One sentence can identify the existing precedent and the remaining difference. Link the affected frame and give the observed result of the interaction check. Skip boilerplate, extra approval steps and unrelated cleanup. Keep the collision check in tooling.

Include before/after exports for the frames changed and name the page and frame in the PR. Register each new product screen or website breakpoint in [the frame list](previews/frames.tsv), with its native filename, frame ID and preview filename. Export changed previews with the bundled CLI using the IDs in that list. Review GitHub’s image diff, including any removed previews or frame registrations.

```sh
"$fc" export "$design" --node 9972914088811 --out docs/design/previews/settings-instructions-light.png
scripts/check-design HEAD
```

The check exports every registered frame from the committed revision and compares it with that revision’s checked-in PNG. After merge, CI runs the same check on the exact main commit. To verify it locally, fetch main and run `scripts/check-design origin/main`. If only a local checkout is missing the page, save any pending work before fast-forwarding it.
