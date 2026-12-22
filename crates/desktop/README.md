# Hull desktop worker

`scripts/macos/build-desktop DIR` builds one macOS executable with two embedded MCP catalogs. Runtime starts a catalog-only process per enabled server and a private stdio process per acting run. EOF interrupts queued and running work. No socket, daemon or runtime installation is needed.

Compared with beta.44, the 48 desktop and 12 browser tool names keep app and window control, AX targets, input, sessions, the cursor, batches, JavaScript, recording and replay, display and capture, visual analysis and browser actions. The three installer and updater tools (`check_for_update`, `install_extension`, `install_ffmpeg`) retired. Hull updates the helper with the app. Vision finds text and candidate shapes. ScreenCaptureKit records video. No external models or encoders are installed.

Read the embedded schemas before porting scripts. Use `desktop.call(name, args)`, fresh `tree[].element_token` handles and screenshot pixel coordinates. Replay resolves named controls again and rejects stale capture IDs. JSON redaction cannot mask pixels. The browser can use a new isolated profile or a running Chromium browser with DevTools enabled. Downloads require an isolated profile.

The [DeskDive macOS implementation](https://github.com/lymvista/DeskDive/tree/50f0b03a6792bba593bbe6c72013dd4a2f12b6db/src/desktop) informed the observation flow. Hull uses AppKit, Accessibility and per-process events to preserve background operation. Window numbers, local event coordinates and virtual displays depend on private macOS interfaces.

Run `python3 crates/desktop/tests/browser.py DIR/hull-desktop` with Chrome installed and `python3 crates/desktop/tests/desktop.py DIR/hull-desktop` with Accessibility and Screen Recording access.
