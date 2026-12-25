# Settings > MCP servers

Job: Manage the MCP servers available to all seats, without opening a project.
Primary actions: Add server or explicitly import a registered project's configuration.

## Design status

The live FigCraft page is a visual reference in progress for the app-wide registry. Its older project-scoped frames do not define the current behavior; Design will reconcile the frames. Do not infer a live health check from the list.

## States and actions

- The built-in computer-use row uses the [existing row actions](../previews/mcp-row-actions-light.png). Enabling or testing it requests macOS permissions for Hull. Test reads the catalog without opening an agent cursor.
- Loading reads the app-wide registry; an empty registry says no servers have been added. A read failure offers Retry without presenting an empty list as success.
- The page and the sidebar both say "MCP servers". First "Your servers", with the empty state inside that section. Then "Use Hull from other apps" with the Hull MCP server row; when it is on, "Show setup" opens the configuration to paste into another app, with Copy.
- Each row leads with the server's own icon when it offers one (an embedded image or a public HTTPS address), and the server glyph otherwise.
- Each row shows a sanitized name, then a "More actions" menu (Test, and Remove unless the server is built in) and the enabled switch on the right edge, so switches line up. Sign in shows only when it is needed. While a test runs the status line reads "Testing…".
- The line under the name reads "Connected · {n} tools: …", "Sign in needed" (warning colour) or "Couldn't connect: {sanitized reason}" (error colour), and there is no line until the server has been tried. It is what the last run saw; no transport names and no "Last recorded". The page subtitle is "Connect tools and services your agents can use." Edit in mcp.json and Add server are page actions on the title line.
- Add and Edit support Stdio and Streamable HTTP. Saving an enabled server may start it and make its tools available to all seats. Enabling, disabling and removing are explicit actions.
- Existing configuration values are write-only: editing offers Keep, Replace or Clear as applicable, never reveals saved commands, arguments, paths, URLs, environment values or headers. Do not show raw configuration or error details in rows, notices or logs.
- Hull does not read or launch a project's `.mcp.json`. Servers are added only through Add; viewing and editing do not start servers.
- If a change was saved but refresh failed, restart Hull before changing MCP settings rather than replaying the change. If it was not saved, restart before changing MCP settings.

## Keyboard

Follow the displayed control order, with visible focus on each action. Dialogs retain their existing focus and dismissal behavior.
