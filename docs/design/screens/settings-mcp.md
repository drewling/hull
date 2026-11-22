# Settings > MCP: project servers
Job: See the MCP servers this project uses, add one, and check whether each is registered, skipped or unknown.
Primary action: Add server. Search servers filters the list. Refresh status re-checks status when Runtime provides a real check; no control is shown that does nothing.

## Status
Design approved (user, thread 55834575545: the MCP designs are approved). Implementation target, not built on main. FigCraft references: list 64424554585 (title "MCP", subtitle "Connect tools and data to your agents in this project.", "Servers" with a count, Search servers, Refresh status, Add server); server tools 64424556163; Add/Edit 64424556585; Remove 64424555226; paste 64424555788; choose 64424558287; outcomes 64424558581, 64424558765, 64424558771, 64424558777. Current main shows only the read-only snapshot page with title "MCP servers"; the list, controls and paste flow are not built. Unobserved and open: populated list, server tools, Add/Edit, Remove, paste, choose, and every outcome state.

## States
| State | What shows |
|---|---|
| Loading | "Reading MCP servers for this project…" while the stored snapshot is being fetched. Reset to Loading when the selected project changes. Never shown as "None" or "no observation". |
| No project | "Open a project to see its MCP servers." No list. |
| No snapshot, no recorded issue | "No successful observation yet for this project." No list. |
| No snapshot, recorded issue | "MCP servers couldn't be read for this project." No list and no earlier rows, because there is no earlier snapshot. |
| Snapshot, empty | "No MCP servers were configured at the last project open." Historical copy, never present tense. |
| Snapshot, with rows | Rows of the snapshot under the source label "Last successful registration" when a recorded issue exists, otherwise "As of the last project open". Each row shows name, transport and one of Registered, Skipped or Unknown. |
| Any snapshot, recorded issue | Adds one separate note to the state above: "A project-open issue is recorded; its recency is unknown." The note stays while an issue is recorded. This spec does not define when an issue is cleared. |

## Rules
- Label the page with its historical source: "Last successful registration" when an earlier snapshot is shown, otherwise "As of the last project open". Timing: the snapshot is the last Runtime registration snapshot taken when the project was opened, not a fresh read on each selection. Selecting a project shows its stored snapshot; Loading appears only while that snapshot is being fetched. The snapshot itself shows no health and no "connected" wording; a health reading comes only from Refresh status.
- Name and transport are optional in the snapshot. When the name is absent, show "Unnamed server" (a UI-only fallback label); when the transport is absent, show "Unknown transport". Never guess either from the status. Render name and transport as plain escaped text, never as markup or links.
- Status words are fixed: Registered, Skipped, Unknown. Do not reword them per entry.
- No raw error text, server command, URL, environment or config value appears on the page.
- Controls are real or absent. Add server opens the Add/Edit form. Row actions (Edit, Remove) appear only when the server's config can be changed here. Refresh status is shown only when Runtime exposes a real health check; the snapshot alone never implies health. Search filters the rows shown and changes no config.
- Keyboard: tab order follows the frame layout: Search servers (left), Add server, then Refresh status (below), then each row action. Focus rings on every stop. Rows without an action are not tab stops.

## Ownership
Design: this spec and the IA row. App: the Settings parent route and project glue, in a separate PR after this spec and the exact child API are committed. The live FigCraft guest is not saved or reloaded for this spec.
