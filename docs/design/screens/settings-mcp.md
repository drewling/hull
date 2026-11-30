# Settings > MCP servers

Job: Manage the MCP servers available to all seats, without opening a project.
Primary actions: Add server or explicitly import a registered project's configuration.

## Design status

The live FigCraft page is a visual reference in progress for the app-wide registry. Its older project-scoped frames do not define the current behavior; Design will reconcile the frames. Do not infer a live health check from the list.

## States and actions

- Loading reads the app-wide registry; an empty registry says no servers have been added. A read failure offers Retry without presenting an empty list as success.
- Each row shows a sanitized name, transport, enabled control, Edit and Remove. Status is labelled **Last recorded**: Registered, Skipped or Not observed. It is not a live connection or health claim.
- Add and Edit support Stdio and Streamable HTTP. Saving an enabled server may start it and make its tools available to all seats. Enabling, disabling and removing are explicit actions.
- Existing configuration values are write-only: editing offers Keep, Replace or Clear as applicable, never reveals saved commands, arguments, paths, URLs, environment values or headers. Do not show raw configuration or error details in rows, notices or logs.
- Import from project requires a registered project and an explicit preview. New entries default to Import; identical and invalid entries are skipped. Name conflicts default to Skip, with explicit Rename or Replace; replacements require confirmation. An expired preview must be refreshed and reviewed again.
- Import leaves the project `.mcp.json` untouched. Project configurations are not automatically promoted or launched; viewing, editing and previewing do not start servers. Confirming an import refreshes the registry and may start enabled servers.
- If a change was saved but refresh failed, restart Hull before changing MCP settings rather than replaying the change. If it was not saved, restart before changing MCP settings; an unsaved import needs a new preview.

## Keyboard

Follow the displayed control order, with visible focus on each action. Dialogs retain their existing focus and dismissal behavior.
