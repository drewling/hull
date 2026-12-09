# Native Windows development build

The Windows x64 development build includes the native Hull desktop and its
standalone CLI. Build from an x64 Visual Studio Developer PowerShell with the
toolchain pinned in `rust-toolchain.toml` and the Windows SDK available.

```powershell
cargo build --locked -p hull-app -p hull-cli
./target/debug/hull-app.exe --data-dir (Join-Path $PWD '.hull-preview-data')
```

Use `HULL_DATA_DIR` to point the CLI at the same directory. Without an override,
both use `%LOCALAPPDATA%\Hull`. While Hull is open, `hull status`, `hull projects`
and `hull -p` use an owner-only Windows named pipe to the app. Closing a client
during `hull -p` cancels that run. The standalone `hull run` command needs the
desktop closed or a different data directory.

The [Windows x64 review build](windows-preview.md) uses schema 104. Use a
disposable profile. Hull backs up older alpha databases and starts fresh.

The default desktop build includes local dictation. For a build without voice
dependencies, use `cargo build --locked -p hull-app --no-default-features`.

Windows project commands use the system Windows PowerShell with a filtered
environment. The project file tool can create files inside registered projects
using relative paths or replace an existing file when its expected SHA-256
matches. Replacement preserves the file's owner, group and access rules and
refuses changed content. Seats can claim existing project files. Windows resolves
the canonical directory entry so case and short-name aliases do not start a second
claim. Windows `project.edit` supports whole-file and paged read receipts.
`project.apply_patch` can add, update and delete project-relative files. It
requires a matching read for updates and a whole-file read for deletion. If a
later operation cannot be applied, Hull lists the files it confirmed changed.
These tools honor claims for existing files. Newly created local data directories
restrict access to the current Windows user and pass that rule to new files,
including the database.
Local keyless providers and MCP stdio and HTTP transports work with a compatible
configuration. Settings can save provider API keys in a current-user DPAPI
snapshot with owner-only access. Hull preserves existing credential bytes if it
cannot read the protected snapshot. Settings can also save and remove MCP
registrations in a protected local profile. Live subscription sign-in and MCP
sign-in still need qualification.

Settings > Appearance offers **Keep PC awake while seats work**. When enabled,
Hull requests that Windows avoid idle system sleep while seats work on AC power.
The setting is off by default and permits the display to sleep.

## Package signed update assets

Build the desktop and CLI with the release profile. Stage both executables, the
pinned Cua Driver binaries and notices under `cua-driver/`, Hull's `LICENSE`,
`README.txt`, and the hound 3.5.1 license at `licenses/hound-3.5.1.txt`. Run the
packager with Python 3.11 or later and OpenSSL 3.

```powershell
python scripts/windows/package-release.py --tag $releaseTag --layout $layout `
    --output $assets --signing-key $signerFile --publisher-key $publisherPin
```

Supply a publisher-managed Ed25519 PEM signing key and its raw 32-byte public
pin. Keep the private key outside the layout and checkout. The packager verifies
the signature against the pin before making the output directory available.

The existing Release workflow includes Windows when dispatched from main with
the Windows option selected. Configure the publisher PEM as the
`HULL_WINDOWS_UPDATE_SIGNER` secret and the matching raw public pin as a 64-digit
hex `HULL_WINDOWS_UPDATE_PUBLIC_KEY` variable. The job checks the tag and
changelog before signing. Both platform assets must come from the same commit.

The output contains the Windows ZIP, its signed manifest, and an archive SHA-256
line. Combine that line with the macOS archive checksum for a two-platform
release. Manifest signing authenticates the update package. Windows executable
signing is a separate release check.

From an extracted release, `hull-app.exe --install-managed` copies the checked
layout into the current user's private `%LOCALAPPDATA%\Hull Desktop` directory
and starts the installed desktop. It refuses to replace an existing managed
installation. A managed build with the publisher pin offers **Update and
restart** in About for a newer Windows release. Hull verifies the release
signature and executable checksums, stages the candidate beside the installed
slot, waits for active work, drains the runtime, and authorizes the external
`hull-updater.exe` to switch slots and restart with the same profile and
arguments. A loose development executable continues to open the release page.

## Historical baseline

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

For this baseline, read the pinned channel from `rust-toolchain.toml`, then confirm that its
Windows x64 variant is already installed. Stop if it is absent.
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
$toolchainChannel = (Select-String -Path rust-toolchain.toml -Pattern '^channel\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
if ([string]::IsNullOrWhiteSpace($toolchainChannel)) { throw "Could not read the pinned Rust channel." }
$env:RUSTUP_TOOLCHAIN = "$toolchainChannel-x86_64-pc-windows-msvc"

try {
    $env:CARGO_TARGET_DIR = Join-Path $baselineRoot "target"
    $sourceCommit = (git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw "Run from the intended Hull checkout." }
    $dirtyPaths = git status --porcelain
    if ($LASTEXITCODE -ne 0 -or $dirtyPaths) { throw "Use a clean checkout for exact-commit attribution." }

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
installed executable. Continue only when `app-result.txt` records exit code `0` and the
executable exists. Launch it with a new scratch data directory:

```powershell
$app = Join-Path $baselineRoot "target\debug\hull-app.exe"
$scratchData = Join-Path $baselineRoot "data"
if ((Get-Content (Join-Path $baselineRoot "app-result.txt") -Raw) -notmatch 'exit_code=0' -or !(Test-Path $app -PathType Leaf)) {
    throw "The native app build did not produce a usable executable."
}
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
