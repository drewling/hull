# Settings > MCP: project server snapshot
Job: See which MCP servers the current project registered when it was last opened, and whether each one was registered, skipped or unknown. This is a read-only view, not a health check.
Primary action: none. The page has no add, edit, remove, refresh or retry control.

## Status
Target, not approved and not implemented. Live FigCraft frames are proposed references only: list 64424554585, server tools 64424556163, Add/Edit 64424556585, Remove 64424555226, paste 64424555788, choose 64424558287, outcomes 64424558581, 64424558765, 64424558771, 64424558777. Thread 55834575024 asks for MCP and Skills settings pages but does not approve these frames. The user's open comment 55834575534 says the MCP states feel overcomplicated. No parity claim.

## States
| State | What shows |
|---|---|
| Loading | "Reading MCP servers for this project…" while the snapshot is fetched. Reset to Loading whenever the selected project changes. Never shown as "None" or "no observation". |
| No project | "Open a project to see its MCP servers." No list. |
| No successful snapshot | "MCP servers haven't been read for this project yet." No list. |
| Successful empty | "No MCP servers were configured at the last project open." Historical copy, never present tense. |
| Unavailable (no snapshot) | "MCP servers couldn't be read for this project." Shown only when no earlier successful snapshot exists. No raw error, path or config. |
| Earlier snapshot, recorded project-open issue | The rows of the last successful registration, under the source label "Last successful registration", and a separate note: "A project-open issue is recorded; its recency is unknown." The rows keep their own statuses. The notice is generic and reads "Latest project-open status unavailable."; it never names the error. No raw error, timestamp or health. |
| Earlier empty snapshot, recorded project-open issue | The historical empty state ("No MCP servers were configured at the last project open.") under the source label "Last successful registration", plus the same separate note "A project-open issue is recorded; its recency is unknown." |
| No snapshot, recorded project-open issue | Generic unavailable: "MCP servers couldn't be read for this project." No list, no earlier rows. |
| No snapshot, no recorded issue | "No successful observation yet for this project." No list. |
| Populated | One row per entry: name (or "Unnamed server"), transport (or "Unknown transport"), and a status: Registered, Skipped or Unknown. |

## Rules
- Label the page with its historical source: "Last successful registration" when an earlier snapshot is shown, otherwise "As of the last project open". Timing: the snapshot is the last Runtime registration snapshot taken when the project was opened, not a fresh read on each selection. Selecting a project shows its stored snapshot; Loading appears only while that snapshot is being fetched. Show no timestamp, no health, and no "connected" wording.
- Name and transport are optional in the snapshot. When the name is absent, show "Unnamed server" (a UI-only fallback label); when the transport is absent, show "Unknown transport". Never guess either from the status. Render name and transport as plain escaped text, never as markup or links.
- Status words are fixed: Registered, Skipped, Unknown. Do not reword them per entry.
- No raw error text, server command, URL, environment or config value appears on the page.
- No add, edit, remove, refresh or retry control, and no control that implies one.
- Keyboard: rows are not focusable unless they have an action; the page has no action to focus.

## Ownership
Design: this spec and the IA row. App: the Settings parent route and project glue, in a separate PR after this spec and the exact child API are committed. The live FigCraft guest is not saved or reloaded for this spec.
