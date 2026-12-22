# Settings > MCP servers

Job: Manage the MCP servers available to all seats, without opening a project.
Primary actions: Add server or explicitly import a registered project's configuration.

## Design status

The live FigCraft page is a visual reference in progress for the app-wide registry. Its older project-scoped frames do not define the current behavior; Design will reconcile the frames. Do not infer a live health check from the list.

## States and actions

- The built-in computer-use and browser-use rows use the [existing row actions](../previews/mcp-row-actions-light.png). Enabling or testing computer-use requests macOS permissions for Hull. Test reads the catalog without opening an agent cursor or starting a browser.
- Loading reads the app-wide registry; an empty registry says no servers have been added. A read failure offers Retry without presenting an empty list as success.
- Each row shows a sanitized name, transport, enabled control, Edit and Remove. Status is labelled **Last recorded**: Registered, Skipped or Not observed. It is not a live connection or health claim.
- Add and Edit support Stdio and Streamable HTTP. Saving an enabled server may start it and make its tools available to all seats. Enabling, disabling and removing are explicit actions.
- Existing configuration values are write-only: editing offers Keep, Replace or Clear as applicable, never reveals saved commands, arguments, paths, URLs, environment values or headers. Do not show raw configuration or error details in rows, notices or logs.
- Hull does not read or launch a project's `.mcp.json`. Servers are added only through Add; viewing and editing do not start servers.
- If a change was saved but refresh failed, restart Hull before changing MCP settings rather than replaying the change. If it was not saved, restart before changing MCP settings.

## Keyboard

Follow the displayed control order, with visible focus on each action. Dialogs retain their existing focus and dismissal behavior.
