# Hull desktop worker

`scripts/macos/build-desktop DIR` builds one macOS executable with an embedded MCP catalog. Runtime starts one catalog-only process and a private stdio process per acting run. EOF interrupts queued and running work. No socket, daemon or runtime installation is needed.

The tools cover app and window control, AX targets, input, sessions, the cursor, batches, recording and replay, display and capture and visual analysis. JavaScript runs in code mode, around these calls. Vision finds text and candidate shapes. ScreenCaptureKit records video. No external models or encoders are installed.

Read the embedded schemas before porting scripts. Use fresh `tree[].element_token` handles and screenshot pixel coordinates, or window points where a window has no screenshot. A token stays good while its element does. Replay resolves named controls again and rejects stale capture IDs. JSON redaction cannot mask pixels. Foreground switching and undirected input are unavailable. Vision icon candidates are shape hints.

A browser window the worker opened a page in takes input only while it shows that page, or, while it has no tab bar, whatever it has since moved to. Elsewhere in a browser, Command-W and Command-R are refused. A browser ignores those keys in the background and raises itself to open a window, so the worker closes and reloads its tab with Apple events, through the standard scripting dictionary. macOS asks the user once per browser. A browser without that dictionary, such as Firefox, keeps the tab open, and Safari has no reload command. No tool brings an app forward. A browser sent a link, or clicked on a button such as Aside's Open as tab, brings itself forward anyway, so the worker puts the user's app back through the window server. The browser can still have the keyboard for some milliseconds.

Chromium offers no press on a page's controls until a screen reader asks, so the worker turns that on (AXEnhancedUserInterface) when it first reads a browser and off when its run ends. Chromium behind other apps also drops a key that carries more than one UTF-16 unit, so it is typed one character a key, and emoji and new lines need `set_value` (or Shift-Return). A window that others hide completely still takes input but may stop drawing, so a read of one says so.

Set travel on `start_session`; the pointer swings from its tip on its own and Reduce Motion holds it still. Recording follows the starting session unless `scope` is `"run"`. Stop recording in the starting session. See the [agent guide](../runtime/src/skills/hull-app.txt) for examples.

The [DeskDive macOS implementation](https://github.com/lymvista/DeskDive/tree/50f0b03a6792bba593bbe6c72013dd4a2f12b6db/src/desktop) informed the observation flow. Hull uses AppKit, Accessibility and per-process events to preserve background operation. Window numbers, window capture, local event coordinates and virtual displays depend on private macOS interfaces.

Run `python3 crates/desktop/tests/desktop.py DIR/hull-desktop` with Accessibility and Screen Recording access.
