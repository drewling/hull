Hull for Windows x64
====================

This is an unsigned development preview for testing, not a published Hull
release. Extract the entire ZIP to a local folder and keep its subfolders.
The ZIP includes the desktop, CLI, managed updater, Cua Driver 0.73.3, its
notices, and executable checksums. BUILD.json beside the ZIP identifies the
exact source commit and archive SHA-256. Compare that hash before opening it.

Start hull-app.exe from the extracted folder. In Settings > Providers, sign
in to OpenAI / ChatGPT, add an API key, or configure a local provider. Add a
disposable project folder and ask its lead to edit a disposable file. Reopen
the app to check that the project, chat, and file remain.

The app and CLI use %LOCALAPPDATA%\Hull by default. To keep this preview out
of your normal profile, start PowerShell in the extracted folder and run:

  $profile = Join-Path $env:LOCALAPPDATA 'Hull Preview Data'
  .\hull-app.exe --data-dir $profile
  $env:HULL_DATA_DIR = $profile
  .\hull.exe status --json

For a first managed installation, close the preview app and run the extracted
desktop with --install-managed. If you used the separate profile above, run
`.\hull-app.exe --install-managed --data-dir $profile` from the same PowerShell
session so the installed app opens that same project and chat. The installed
launcher then lives under %LOCALAPPDATA%\Hull Desktop. Profiles created by
older previews with inherited Windows permissions cannot yet use managed
updates. The in-app updater requires a release signed by
the publisher key compiled into the installed app. This unsigned preview
does not establish a public update channel.

Windows 11 Home 25H2 on an x64 Rook host has been tested with Visual C++
runtime files present. A clean Windows installation without development
tools, other Windows versions, and a public update through a published
release remain to be qualified. If Windows reports missing MSVCP140 or
VCRUNTIME140 files, install Microsoft's current Visual C++ v14 x64
Redistributable from:
https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/

Compared with the Mac release, macOS Services integration, Finder actions,
menu bar behavior, Apple Keychain, and native Mac dictation are Mac-specific.
Windows uses Explorer Send To, Windows Credential Manager, current-user DPAPI,
Windows system appearance preferences, and a native Windows voice path.
Some workflows and visual states are still under parity review.

Project history stays on this PC. Provider requests go to the provider you
choose, and connected MCP servers receive the tool inputs sent to them.
