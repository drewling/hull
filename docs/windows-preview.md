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
older previews with inherited Windows permissions need an explicit offline ACL
migration before managed installation. Close every Hull process using the
profile, then run the console CLI from the extracted preview folder:

  .\hull.exe profile-acl migrate

This repairs the default %LOCALAPPDATA%\Hull profile. For a separate profile,
run `.\hull.exe profile-acl migrate --data-dir $profile`. The command prints
its result and exits without launching Hull. It refuses unexpected owners,
reparse points, hard-linked files, extra data streams, active writers, and
profiles within the managed installation. A failure leaves managed updating
blocked. The migration copies the profile's data files to a private directory
under %LOCALAPPDATA%\Hull Profile ACL Backups and verifies SHA-256 hashes before
changing permissions. `hull.sqlite.lock` is a coordination file and is omitted
from the copy. Keep the printed backup path until you have reopened the same
project and chat and completed a signed managed update.

The command holds Hull's store lock and blocks writes to each opened data
file. Windows still allows another process to create a child in a directory
while its handle is held. Hull compares entry names, file identities and sizes
with the backed-up inventory before and after ACL changes. A mismatch fails
the command and retains the backup. Close other processes that can write into
the profile before running it.

To restore, close Hull, set `$backup` to the path printed by the migration and
set `$profile` to the original profile path. Check every backed-up file against
the manifest, retain the failed profile under another name, copy `data` back,
and check the restored files. Run this in PowerShell from the extracted preview:

  $manifest = Get-Content -LiteralPath (Join-Path $backup 'manifest.json') -Raw | ConvertFrom-Json
  function Test-ProfileCopy($root) {
    foreach ($entry in $manifest.profile_files | Where-Object { -not $_.directory }) {
      $file = Join-Path $root $entry.path
      if ((Get-Item -LiteralPath $file).Length -ne $entry.bytes) { throw "Size mismatch: $file" }
      if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant() -ne $entry.sha256) { throw "Hash mismatch: $file" }
    }
  }
  Test-ProfileCopy (Join-Path $backup 'data')
  Move-Item -LiteralPath $profile -Destination "$profile.failed-$(Get-Date -Format yyyyMMddHHmmss)"
  Copy-Item -LiteralPath (Join-Path $backup 'data') -Destination $profile -Recurse
  Test-ProfileCopy $profile
  .\hull.exe profile-acl migrate --data-dir $profile

The retained backup is never removed by the migration command. The lock file
is regenerated when Hull next opens the profile.

The in-app updater requires a release signed by
the publisher key compiled into the installed app. This unsigned preview
does not establish a public update channel.

Windows 11 Home 25H2 on an x64 Rook host has been tested. This build statically
links the Visual C++ runtime, so there is no separate runtime installer in the
preview. A clean Windows installation without development tools, other Windows
versions, and a public update through a published release remain to be
qualified.

Compared with the Mac release, macOS Services integration, Finder actions,
menu bar behavior, Apple Keychain, and native Mac dictation are Mac-specific.
Windows uses Explorer Send To, Windows Credential Manager, current-user DPAPI,
Windows system appearance preferences, and a native Windows voice path.
Some workflows and visual states are still under parity review.

Project history stays on this PC. Provider requests go to the provider you
choose, and connected MCP servers receive the tool inputs sent to them.
