# Native Windows build baseline

This is an experimental bring-up procedure, not a claim of Windows support.
The first product milestone is a native Windows x64 desktop window with voice
disabled. The CLI is only a diagnostic for separating shared Runtime failures from
desktop failures. Voice, installers, releases and full platform parity are outside
this milestone.

## Desktop-only entry

The full agent app still stops in Unix-dependent Runtime code. The separate
[Windows desktop preview](windows-desktop-preview.md) tests native GPUI window
and input behavior without linking or simulating Runtime. Its build and smoke
results are pending; it is not a regular Windows-support claim.

## Current evidence

The initial source inspection used main at
`04864018599b5a1b4288aa11d2664743f14605b7` on 2026-12-07.

| Check | Initial result |
| --- | --- |
| Native Windows build | Failed, exit 101, 2026-12-07 18:57:51–19:01:28 UTC |
| First reported failing crate | `hull-store`, 85 compiler errors |
| First diagnostic family | E0433: Unix-only imports unavailable on Windows; unresolved file descriptors and Unix filesystem operations |
| CLI build or execution | No measured CLI receipt supplied |
| Desktop window, input, resize, close and relaunch | Not run: the build produced no app |
| Repository checks (`scripts/pre-push`, Rust suite) | Not run in the authoring turn |

Rook executed `cargo build --locked -p hull-app --no-default-features` at exact
draft commit `01e31f1411bd3ba1f3a83010065e8b9233f66978` with isolated scratch paths.
Kit relayed the measured receipt: native Windows x64, NT build 26200, MSVC,
Windows SDK 10.0.26100.0, and the pinned Rust 1.100.0 toolchain. This is a sanitized
receipt summary; a full compiler log is not included here.

The reported source locations include `cursor_signing.rs:11`,
`persistence.rs:10`, `portable_instruction_update.rs:11` and
`project_paths.rs:3` in `crates/store/src`. The failures include
`std::os::unix`, `std::os::fd`, `openat` and Unix flags. The next bounded
implementation step is to isolate these Unix paths and explicitly reject optional
operations that have no equivalently safe Windows implementation. The patch must
be rebuilt at its own exact commit; the measured failure above applies only to
the draft baseline commit.

The source contains Windows portability work to investigate, not measured
compiler output:

- [Shell output](../crates/runtime/src/shell.rs) imports Unix `FileExt` and calls
  `read_exact_at` / `write_all_at`.
- [Login-shell capture](../crates/runtime/src/shell_environment.rs) uses Unix
  permissions and `/usr/bin/env`.
- [Process launching](../crates/runtime/src/bounded_process.rs) uses Unix process
  groups and has Unix-only termination helpers.
- [Project paths](../crates/store/src/project_paths.rs) and
  [instruction writes](../crates/store/src/portable_instruction_update.rs) use
  Unix identity and descriptor-relative filesystem operations.

These are independent of the optional app voice feature. Neither disabling voice
nor building the CLI establishes that the shared Runtime is portable. Capture the
native result before choosing the first implementation change; dependency,
toolchain or linker failures may occur before any of these source files compile.

## First source patch: explicit platform limits

The first source patch keeps the existing Unix implementations intact behind
`cfg(unix)`. On Windows, ordinary SQLite persistence and project-root validation
retain their shared code paths. Two operations are explicitly unavailable until equivalent
platform safeguards are implemented:

- Persistent task-result cursor signing and continuation: no key sidecar is
  created and no unsigned continuation is accepted. A task-result page that needs
  no cursor can still be returned.
- Atomic portable-instruction replacement: it returns before touching the source
  file or SQLite metadata.

Both report `StoreError::UnsupportedPlatform`, surfaced as
`RuntimeStoreErrorKind::UnsupportedPlatform`. This is not a weaker path-based
write implementation or an in-memory signing-key fallback. Unix HMAC format,
private key checks, descriptor-relative identity checks and atomic writes are
unchanged. Native rebuild and behavior tests for this patch remain pending.

## Next source patch: unauthenticated provider capability

Kit's incremental native build of store patch
`6ef811433269943508a6ca22985f6647617ca6f6` moved past the original Store diagnostics.
The next reported blocker was `hull-providers`: eight diagnostics from the Unix
credential backend, beginning with E0433 in `credential_file.rs:13`, then POSIX
locks, flags and modes. Remaining jobs were winding down when Kit reported this;
no final exit status was supplied and no app had been produced.

The provider prototype patch leaves the existing protected Unix backend intact.
On unsupported platforms it rejects credential reads, writes, removals and locks,
including environment-based and preview credential resolution. It does not read
existing credential files, create a plaintext substitute or use an ephemeral
signing/authentication fallback. OAuth begin/completion and Runtime sign-in decline before opening a browser,
binding a callback port or changing metadata. Manager construction itself stays
available so an unavailable saved route does not prevent local Runtime startup.
Status reports a distinct unsupported-platform reason.

The Providers page explains the limitation and omits sign-in / add-provider
controls. The native desktop milestone remains unauthenticated. These code paths,
the new behavior tests and the displayed UI still need verification at the exact
provider-patch commit; clearing an earlier crate's diagnostics is not a successful
desktop build.

## MCP prototype boundary

Kit's native build of `70b414a120f827dd96db4b4ba4ff5888f241a6f3` did not repeat
the earlier Store/Providers diagnostics in the observed output. It then reported
two `hull-mcp` errors: E0433 at `crates/mcp/src/oauth.rs:5` for Unix imports,
and E0599 at line 50 for POSIX directory mode. Other jobs were still winding
down when reported; no final exit status or app launch is asserted here.

The MCP patch keeps the Unix token store and protocol behavior unchanged.
On Windows, token load/save/clear, OAuth sign-in and stored-session restoration
are explicitly unsupported. Stdio and HTTP session entry points also return
`McpError::UnsupportedPlatform` before starting any transport. No token-file,
callback-listener, browser or network work is performed by these entry points.
MCP connectivity and authentication are outside the local desktop milestone.

Native compilation, the added synthetic-token / no-transport tests and the
desktop UI still require verification at the exact MCP patch commit.

## Separate Runtime guard and source audit

A separate commit gates the existing bounded-process implementation and login-shell
capture to Unix. On Windows, bounded execution retains the input-limit,
pre-cancellation and project-authority checks, then reports
`unsupported_platform` before a spawn. The low-level spawn seam returns a typed
unsupported result. Login-shell capture returns `RuntimeError::UnsupportedPlatform`
(or the existing cancellation error), without manufacturing a captured environment.

No Windows process-group probe, kill or cleanup-success substitute is added.
The Unix process, pipe-drain, cancellation and descendant-cleanup bodies stay intact.
The new Windows behavior tests have not run; this is not a claim that Runtime
or the app now compiles.

Source audit at `70b414a120f827dd96db4b4ba4ff5888f241a6f3` identifies remaining work:

| Location | Remaining platform boundary |
| --- | --- |
| `crates/runtime/src/shell.rs:4,228,463` | Unix positional file I/O in the shell-task log registry |
| `crates/runtime/src/project_root.rs:9,116` | Pinned directory descriptors, file identity and no-follow traversal |
| `crates/runtime/src/project_file_write.rs:9,167` | Descriptor-relative atomic replacements and identity verification |
| `crates/runtime/src/project_definition.rs:338,375` | Unix-only root/read definitions called by portable-import code |
| `crates/app/src/runtime_data/bootstrap/runtime_host.rs:281` | Startup currently requires successful login-shell capture |
| `crates/cli/src/runtime_setup.rs:69` | CLI startup requires `SHELL` and captured environment |
| `crates/app/src/runtime_data/bootstrap/runtime_host.rs:360` | Default data path still uses macOS HOME/Library; continue using explicit scratch data |

The Runtime guard does not resolve the startup dependency or these project-file
capability boundaries. They need separately scoped changes and a native compiler
result. In particular, do not replace directory handles with unchecked path strings,
return fake identity/cleanup success, or enable subprocesses merely to reach the
desktop milestone.

## Prepare an isolated run

Use a native Windows x64 PowerShell session in a separate feature-branch checkout
of `drewling/hull`. Leave other worktrees, running apps and the existing Hull data
directory alone. Read [CONTRIBUTING.md](../CONTRIBUTING.md) and
[AGENTS.md](../AGENTS.md) first.

Use existing Git, rustup, the installed MSVC host toolchain pinned in
[rust-toolchain.toml](../rust-toolchain.toml), and existing C++ build tools / Windows
SDK. Record their versions. If a prerequisite is missing, stop and record that
environment blocker before installing anything. These instructions do not install
tools, change execution policy, configure credentials or modify machine settings.

Start at the intended checkout root and verify it:

```powershell
git rev-parse --show-toplevel
git branch --show-current
git rev-parse HEAD
git status --short
rustup toolchain list
```

For this baseline, confirm that
`1.100.0-x86_64-pc-windows-msvc` is already installed. Stop if it is absent.
Use the x64 developer shell supplied by the existing C++ build-tools installation
when its environment is needed; do not assume a missing linker is a Hull defect.

## Collect the app build

The following runs the documented entry point with a private temporary Cargo
target. It restores the two process environment overrides afterward. It does not
dump the environment, Git remotes or credentials. Logs remain local; review paths,
URLs and diagnostic text before copying excerpts into a PR.

```powershell
$baselineRoot = Join-Path ([IO.Path]::GetTempPath()) ("hull-windows-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $baselineRoot -ErrorAction Stop | Out-Null
$previousTarget = $env:CARGO_TARGET_DIR
$previousToolchain = $env:RUSTUP_TOOLCHAIN

try {
    $env:CARGO_TARGET_DIR = Join-Path $baselineRoot "target"
    $env:RUSTUP_TOOLCHAIN = "1.100.0-x86_64-pc-windows-msvc"
    $sourceCommit = (git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw "Run from the intended Hull checkout." }

    @(
        "observed_utc=$([DateTime]::UtcNow.ToString('o'))"
        "source_commit=$sourceCommit"
        "os=$([Environment]::OSVersion.VersionString)"
        "process_architecture=$env:PROCESSOR_ARCHITECTURE"
        "native_architecture_hint=$env:PROCESSOR_ARCHITEW6432"
        "target_directory=$env:CARGO_TARGET_DIR"
    ) | Set-Content -Path (Join-Path $baselineRoot "host.txt") -Encoding UTF8
    rustc --version --verbose 2>&1 | Tee-Object -FilePath (Join-Path $baselineRoot "rustc.txt")
    if ($LASTEXITCODE -ne 0) { throw "The installed Rust toolchain is unavailable." }
    cargo --version 2>&1 | Tee-Object -FilePath (Join-Path $baselineRoot "cargo.txt")
    if ($LASTEXITCODE -ne 0) { throw "Cargo is unavailable." }

    $started = [DateTime]::UtcNow
    cargo build --locked -p hull-app --no-default-features 2>&1 |
        Tee-Object -FilePath (Join-Path $baselineRoot "app-build.log")
    $appExitCode = $LASTEXITCODE
    @(
        "started_utc=$($started.ToString('o'))"
        "finished_utc=$([DateTime]::UtcNow.ToString('o'))"
        "command=cargo build --locked -p hull-app --no-default-features"
        "exit_code=$appExitCode"
    ) | Set-Content -Path (Join-Path $baselineRoot "app-result.txt") -Encoding UTF8
    Write-Host "Local receipt: $baselineRoot"
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:RUSTUP_TOOLCHAIN = $previousToolchain
}
```

Observe the build in the foreground with an agreed time budget. If interrupted,
record the interruption and any still-running owned compiler/linker children;
do not label it a completed compiler failure or start a competing build.

Record the first **reported** failing crate, error code, source location and
minimal diagnostic excerpt from `app-build.log`. A dependency download, missing
SDK, linker or toolchain failure is an environment result until investigated.
Parallel compilation can report more than one failing crate; retain all relevant
diagnostics rather than claiming one is necessarily the only blocker.

## Optional bounded CLI diagnostic

Skip this if the app already reports a shared crate failure such as
`hull-runtime`, `hull-store` or `hull-mcp`: another build does not add evidence
about that same failure.

If the app fails in a desktop-specific dependency or app source, a single
`cargo build --locked -p hull-cli` attempt can show whether the shared stack
also fails. Use the same installed toolchain and temporary target by setting and
restoring the process overrides as above. Capture a separate `cli-build.log`,
start/end UTC and exit code. Bound this diagnostic to the remaining agreed budget,
at most ten minutes; interrupt and report an incomplete result if it overruns.

Do not run a prompt, sign in to a provider, install a voice model or open an
existing app data directory for this diagnostic. A successful CLI build is not
desktop acceptance.

## Desktop acceptance after the build passes

Use the `hull-app.exe` produced by the no-default-features build, not a previously
installed executable. Launch it with a new scratch data directory:

```powershell
$app = Join-Path $baselineRoot "target\debug\hull-app.exe"
$scratchData = Join-Path $baselineRoot "data"
& $app --data-dir $scratchData
```

Record the exact source commit and executable path, then observe:

1. A native desktop window opens and reaches a usable shell.
2. Keyboard/text input and pointer interaction work without a provider request.
3. Resizing redraws the window without a crash or stuck frame.
4. Closing exits the app; relaunching with the same scratch data works.
5. Logs and a real screenshot support the observations. Voice remains disabled.

Keep failed or unobserved steps explicit. No installer, release artefact or
platform-parity claim follows from this smoke test.

## Delivery record

Update the initial result table with the measured Windows result and include:

- UTC bounds, exact commit, clean/dirty checkout status and native OS architecture.
- Rust host/toolchain, C++ tools and SDK versions, and command/exit status.
- First reported failing crate(s), exact diagnostics and relevant source links.
- CLI reason/result if attempted, or why it was skipped.
- GUI steps actually observed and any outstanding prerequisite or validation gap.

Keep the PR narrow. Preserve filesystem identity checks, atomic writes, child
cleanup and cancellation semantics when later porting the reported blockers.
The existing self-hosted Mac workflows and release path are unchanged by this
baseline. Follow the contributor checks when an execution environment is
available and report every check that could not run.
