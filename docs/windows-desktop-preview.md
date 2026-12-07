# Native Windows desktop preview

This is a separate experimental entry point, `hull-desktop-preview`, not a Windows
release of the agent app. It exists to verify one real native window: open, accept
input, resize, close and relaunch. Voice and the agent Runtime are not linked.

## Why a separate entry

Kit's exact native voice-off build of
`634eda800fd1cead216e8cb5e65f1af3d420bb6b` ran on 2026-12-07 from 19:51:51
to 19:52:12 UTC and exited 101. It passed the earlier MCP boundary and reported
160 `hull-runtime` compiler errors in Unix-dependent project-file, root-handle,
MCP registry/import, team-file, shell-log and skill-installation paths. No window
was produced. This receipt was supplied by Kit; no new native build is claimed.

Mechanically replacing those APIs would risk file identity, confinement, atomic
writes and process cleanup. The preview leaves those implementations out of its
dependency graph instead of replacing them with successful stubs.

## What is shared, and what is new

Shared with the normal Hull app through `hull-desktop-shell`:

- The existing non-seat embedded SVG/icon asset source and GPUI Kit asset fallback.
  Seat/domain assets remain owned by the normal app.
- The existing native window sizing/titlebar defaults and minimum size.
- The existing body/title font-size constants and spacing scale.
- The same GPUI Kit window/root machinery and GPUI Component input widget.

The preview body is a new diagnostic view, visibly labelled **Hull Desktop
Preview**. It is not the real agent workspace, Inbox, chat, project browser or
Settings. It uses the toolkit's default colors instead of claiming to reproduce
Hull's full custom theme or glass. On Windows its titlebar is opaque and labelled
as a preview; normal Hull window options and macOS behavior are retained.

No WebView, marketing mock, fake tasks, simulated completed work or secret store
is involved.

## Scope and scratch contract

The only launch options are `--help` and
`--scratch-profile <absolute hull-desktop-preview-NAME directory>`.
Other arguments, including project/data-directory, provider, permissions, tool
and process commands, fail with exit 2 before GPUI starts.

The scratch path is a **run identifier only**. The preview does not open, inspect,
create or write that directory. The operator creates it for build logs and smoke
evidence. Text input lives in memory and starts blank on relaunch; no profile or
work persistence is claimed. The application has no filesystem-state writer,
project opener, provider/MCP client, process runner or permission workflow.
This is not an OS filesystem-sandbox claim about graphics-driver/framework caches.

The Cargo package has no default features and no Voice dependency. Its only Hull
dependency is the shared presentation crate. The dependency guard rejects service
edges from either presentation-only package. Existing workflows and release
targets are not changed.

## Exact build and dependency check

Use the already-installed pinned Rust 1.100.0 MSVC x64 host toolchain and existing
Windows SDK, from the exact preview commit. Do not install system tools or change
machine settings to hide a failure.

In a native Windows x64 PowerShell session, verify the worktree and host first:

```powershell
git rev-parse --show-toplevel
git rev-parse HEAD
git status --short
rustc --version --verbose
$profile = Join-Path $env:TEMP ("hull-desktop-preview-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -ErrorAction Stop | Out-Null
```

Use an isolated target and restore the process environment override afterward:

```powershell
$previousTarget = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = Join-Path $profile "target"
    cargo tree --locked -p hull-desktop-preview --target x86_64-pc-windows-msvc -e normal |
        Tee-Object -FilePath (Join-Path $profile "dependencies.txt")
    if ($LASTEXITCODE -ne 0) { throw "Preview dependency inspection failed." }
    cargo build --locked -p hull-desktop-preview --no-default-features 2>&1 |
        Tee-Object -FilePath (Join-Path $profile "build.log")
    if ($LASTEXITCODE -ne 0) { throw "Preview build failed; keep the exact diagnostic." }
    $preview = Join-Path $env:CARGO_TARGET_DIR "debug\hull-desktop-preview.exe"
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
}
& $preview --scratch-profile $profile
```

The focused dependency tree must contain none of `hull-runtime`, `hull-core`,
`hull-store`, `hull-providers`, `hull-mcp` or `hull-voice`. A Cargo.lock entry
elsewhere in the workspace is not proof that the preview links that package.
If `--locked` requests an update, retain the diagnostic and reconcile the lockfile;
do not remove the flag or claim the build passed.

## Native smoke plan

1. Record the exact commit, Windows build, Rust host, build UTC/exit code and
   produced executable. Confirm the native dependency boundary before launch.
2. Launch that executable against the new scratch run. Capture the visible
   **Preview** title and capability-limit text.
3. Click the real input and type a unique sentence through keyboard events.
   Observe selection/editing, typing and the input's clear button. No request is
   sent; the input is not an agent composer.
4. Resize with the native window border, including down to its minimum size.
   Observe redraw and confirm the input still accepts edits.
5. Close with the native close button. Confirm the process exits rather than
   leaving a headless agent or driver running.
6. Relaunch the same executable with the same scratch identifier. Expect a blank
   input and the same preview boundary, not restored agent work.
7. Run `--project synthetic` and `--provider synthetic` separately; each must exit
   2 with the scope explanation and no window/browser/process workflow.
8. Record before/after scratch contents separately from the operator's logs and
   screenshots. Do not inspect real Hull data or credentials.

Use real screenshots and observed exit codes. A successful build is not a
successful smoke test. This authoring turn has no Rook execution route:
compilation, Cargo lock validation, formatting, unit tests, macOS regression and
all visual/native observations remain pending Kit's run.
