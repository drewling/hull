# Hull desktop worker

`scripts/macos/build-desktop DIR` builds one macOS executable with an embedded MCP catalog. Runtime starts one catalog-only process and a private stdio process per acting run. EOF interrupts queued and running work. No socket, daemon or runtime installation is needed.

Compared with beta.44, the 48 tool names keep app and window control, AX targets, input, sessions, the cursor, batches, JavaScript, recording and replay, display and capture and visual analysis. The three installer and updater tools (`check_for_update`, `install_extension`, `install_ffmpeg`) retired. Hull updates the helper with the app. Vision finds text and candidate shapes. ScreenCaptureKit records video. No external models or encoders are installed.

Read the embedded schemas before porting scripts. Use `desktop.call(name, args)`, fresh `tree[].element_token` handles and screenshot pixel coordinates. Replay resolves named controls again and rejects stale capture IDs. JSON redaction cannot mask pixels.

When moving beta.44 scripts, bind a window with `desktop.getApp({pid,windowId})`. Use its `query`, `waitFor`, `verify` and `click` helpers. Foreground switching and undirected input are unavailable. Use `delay_ms` for typing or batch pacing and `post_action_wait` for change detection. For tree deltas pass `since` with a snapshot ID or `"latest"`. A new observation invalidates old handles. Request JPEG with `screenshot_format` and `screenshot_quality`. Vision icon candidates are shape hints.

Set travel on `start_session` or `set_agent_cursor_motion`; the pointer swings from its tip on its own and Reduce Motion holds it still. Recording follows the starting session unless `scope` is `"run"`. Stop recording in the starting session. See the [agent guide](../runtime/src/skills/hull-app.txt) for examples.

The [DeskDive macOS implementation](https://github.com/lymvista/DeskDive/tree/50f0b03a6792bba593bbe6c72013dd4a2f12b6db/src/desktop) informed the observation flow. Hull uses AppKit, Accessibility and per-process events to preserve background operation. Window numbers, local event coordinates and virtual displays depend on private macOS interfaces.

Run `python3 crates/desktop/tests/desktop.py DIR/hull-desktop` with Accessibility and Screen Recording access.
