Hull for Windows x64
====================

Download Hull-VERSION-windows-x64.zip and SHA256SUMS.txt from the same Hull
GitHub release. Check the ZIP's SHA-256 against that file, then extract the
entire ZIP to a local folder. Keep its subfolders together. The archive
includes the desktop, CLI, managed updater, Cua Driver, licenses, and
executable checksums. The Windows executables are not Authenticode signed.

Run hull-app.exe from the extracted folder. For an installation managed by
Hull, close the app and run `hull-app.exe --install-managed` from that folder.
The installed launcher lives under %LOCALAPPDATA%\Hull Desktop. Connect a
provider in Settings > Providers, add a project folder, and give its lead a
task. The app and CLI use %LOCALAPPDATA%\Hull for their profile by default.

To use a separate profile, start PowerShell in the extracted folder and run:

  $profile = Join-Path $env:LOCALAPPDATA 'Hull Separate Data'
  .\hull-app.exe --install-managed --data-dir $profile
  $env:HULL_DATA_DIR = $profile
  .\hull.exe status --json

Use About > Check for Update in a managed installation. Hull verifies the
publisher-signed Windows release manifest and downloaded archive before it
restarts into an update. Profiles created by older Windows previews with
inherited permissions cannot yet use managed updates. Keep a copy of your
project data before changing versions.

Windows 11 Home 25H2 on an x64 Rook host has been tested. This build links
the Visual C++ runtime into the app and updater, so it needs no separate
runtime installer. Other Windows versions and a clean installation without
developer tools remain under qualification.

macOS Services, Finder actions, menu bar behavior, Apple Keychain, and native
Mac dictation are specific to the Mac build. Windows offers Explorer Send To,
Windows Credential Manager, current-user DPAPI, system appearance settings,
and a native Windows voice path. Some workflows and visual states remain
under parity review.

Project history stays on this PC. Provider requests go to the provider you
choose, and connected MCP servers receive the tool inputs sent to them.
