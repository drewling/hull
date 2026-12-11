# Hull Windows x64 review build

Extract the full GitHub Actions artifact to a local folder. Keep `cua-driver`
beside the executables. This is an unsigned preview for Windows x64. If Windows
reports missing `MSVCP140` or `VCRUNTIME140` files, install the [Microsoft Visual
C++ x64 Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/).

From PowerShell in the extracted directory, start Hull with a disposable profile.

```powershell
$env:HULL_DATA_DIR = Join-Path $PWD 'hull-preview-data'
.\hull-app.exe --data-dir $env:HULL_DATA_DIR
```

1. Open **Settings > Providers** and connect a test provider. For OpenAI / ChatGPT,
   complete browser sign-in, then check for **Connected** in Hull.
2. Open a disposable project. Ask a seat to create a test file, then ask it to
   edit the file. Verify the actual contents on disk.
3. Close Hull and reopen it with the same command. Confirm the same project,
   chat, and file are still present.
4. Compare Inbox, the sidebar, Workbench, and Providers with the matching Mac
   flows. Report the Windows version, display scale, and affected screen with
   each difference.

This build uses schema 104. Opening a schema-100 profile with it backs up the
old database and starts a fresh one. Keep the disposable profile separate from
any existing Hull profile. The signed updater and cross-schema project and
chat continuity are still release checks.

`BUILD.txt` records the source commit and `SHA256SUMS.txt` lists the bundled
executable hashes.
