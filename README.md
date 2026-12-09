<p align="center">
  <img src="assets/icon/about.png" width="88" alt="Hull app icon">
</p>

<h1 align="center">Hull</h1>

<p align="center">
  <strong>Run a team of AI agents on your Mac, from one fast native app.</strong><br>
  Talk to one lead. Watch every seat work. Answer the team's questions in one inbox.
</p>

<p align="center">
  <img src="assets/readme/inbox.webp" width="100%" alt="Hull’s Inbox with 11 team questions and “Wait for cost data” selected for Reviewer’s release question.">
</p>

<p align="center"><sub>Captured in the signed macOS app at <a href="https://github.com/drewling/hull/commit/6c85f8c62f74770cf5d35e89d45e4631761e6c79"><code>6c85f8c</code></a> using a sample release-review project.</sub></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#where-it-is-today">Status</a> ·
  <a href="docs/usage.md">Using Hull</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#contributing">Contributing</a>
</p>

Hull is for people who already hand real work to AI agents and want to run several of them as a team instead of juggling terminals. It is written in Rust with [GPUI](https://www.gpui.rs), the framework behind Zed, for a fast native Mac app.

> [!NOTE]
> Hull is in alpha. Get the Mac app or, when included, the Windows x64 preview from [GitHub Releases](https://github.com/drewling/hull/releases). See the [Windows download notes](docs/windows-download.md) for setup and tested versions. See [Where it is today](#where-it-is-today).

## What you get

### Seats you can watch

Every agent in a project is a seat. Open its chat to follow the conversation and status. After connecting a provider, use the composer to message the seat.

<img src="assets/readme/hero.webp" width="100%" alt="The Release review project in dark mode, with five seats in the sidebar, four active tasks and two missions.">

### One inbox for every question

When a seat needs you, the question lands in one inbox with who is asking and whether it blocks other work. Move with J and K and answer from the keyboard.

### Start work in a sentence

Press ⌘N to open Hull chat, or the project's lead chat when a project is open. Describe the task and send it. In a project's lead chat the composer also offers Run now and Schedule. Small jobs need no mission.

<img src="assets/readme/root-delegation.webp" width="100%" alt="Hull delegates a release-notes check to Reviewer, who replies in the same conversation.">

### A model of how you decide

Hull learns from the choices you make and the times you correct it, and keeps a short picture of your preferences instead of a growing pile of rules. You can read it, correct any line, or make it forget where a belief came from.

### Away and return

Turn on Away so Hull can handle ordinary decisions. When you return, a briefing shows what happened and what still needs you.

<img src="assets/readme/away.webp" width="100%" alt="The Away briefing lists questions waiting for a response, with the seat that asked each one.">

### Keyboard first

Press ⌘K to find seats and app actions. In a project, it also finds prompt commands and skills. Choose an action to run it, or choose a command or skill to start work. See [Using Hull](docs/usage.md) for command and skill locations, hooks, MCP and the CLI.

<img src="assets/readme/palette.webp" width="100%" alt="The dark command palette over the project home, showing Settings and shortcuts for the search “settings”.">

The `hull` CLI shares the app's data. `hull -p` runs one prompt through a CLI seat and saves the run and transcript. See the [CLI guide](docs/usage.md#the-hull-cli) for setup and commands.

## Where it is today

Hull is an alpha macOS app. [GOAL.md](GOAL.md) describes the app. The [Hull roadmap](https://github.com/orgs/drewling/projects/3/views/1) shows what’s in progress and what’s next.

## Quick start

Download the latest `Hull-*-macos-arm64.zip` from [Releases](https://github.com/drewling/hull/releases), unzip it and open Hull. The app is signed and needs nothing else installed.

### Build from source

You need macOS and [rustup](https://rustup.rs). The toolchain (Rust 1.100.0) is pinned in `rust-toolchain.toml` and installs itself on first build.

```sh
git clone https://github.com/drewling/hull.git
cd hull
cargo run --release -p hull-app
```

Windows bring-up is experimental. See the [native Windows build baseline](docs/windows.md) for reproducible diagnostics and the minimal desktop acceptance criteria.

Optional for contributors: `scripts/setup-dev` installs the agent skills pinned in `skills-lock.json` (needs Node) and writes a shared target directory and sccache to `~/.cargo/config.toml` if you have none. UI checks also need [Cua Driver](https://github.com/trycua/cua/tree/main/libs/cua-driver), which installs its own skill.

Hull stores its data in `~/Library/Application Support/Hull`. To try it without touching that, use a scratch folder:

```sh
cargo run --release -p hull-app -- --data-dir ~/hull-scratch
```

After launch, open **Settings → Providers** and sign in to OpenAI or Anthropic. Hull keeps provider credentials in `credentials.json` in its data directory, readable only by you.

Build the CLI separately. The commands below use the default app data directory. If you launched with `--data-dir ~/hull-scratch`, set `HULL_DATA_DIR=~/hull-scratch` before running them. If `hull` is not on `PATH`, use `./target/release/hull`, or `~/.hull-target/release/hull` when `scripts/setup-dev` configured the shared target. With a custom `CARGO_TARGET_DIR`, use `$CARGO_TARGET_DIR/release/hull`:

```sh
cargo build --release -p hull-cli
./target/release/hull auth status  # show local credential-reference metadata
./target/release/hull status
./target/release/hull -p "hi"
```

`hull -p` runs one prompt through the CLI seat and saves its run and transcript in Hull's data. See [Using Hull](docs/usage.md#the-hull-cli) for the other commands and their effects.

On first launch, Hull has no project open. Choose a project folder, then press ⌘N, describe a first job, and send it. The project lead can add a seat when the work needs one.

## How it works

You talk to a project lead about an idea. Start a small task directly, or plan larger work as missions and slices. Seats work on assigned tasks, and anything that needs you comes back to the inbox. Your answers inform Hull's user model. Saved work plans keep a seat's steps visible in the seat view and project home. Runtime also includes a project-scoped shell tool for foreground and background work.

```mermaid
flowchart LR
    You((You)) <-->|ideas and answers| Lead
    Lead -->|work| S1[Seat: builder]
    Lead -->|work| S2[Seat: reviewer]
    Lead -->|work| S3[Seat: designer]
    S1 & S2 & S3 -->|questions| Inbox
    Inbox -->|you decide| You
    Inbox -->|your choices| Model[User model]
```

### How light it is

Measured on an Apple M5 with 24 GB, macOS 27.2, at commit `633e4e3c3` (alpha 7 plus later changes) in release builds, with a machine load average of 1.65 after the run. Reproduce with `scripts/ui-capture/dev.sh build` then `scripts/measure-seats --app`.

| Seats | App idle memory | App idle CPU | Runtime memory, seats idle | Runtime CPU per seat while working | Runtime peak memory while working |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 117.5 MB | 0.03% | 13.5 MB | 0.23 s | 28.3 MB |
| 5 | 117.3 MB | 0.03% | 13.6 MB | 0.74 s | 113.4 MB |
| 20 | 117.5 MB | 0.03% | 13.9 MB | 1.15 s | 574.8 MB |

The app columns are the signed Dev `hull-app` opening a scratch store with that many seats, 30 seconds after a 15 second settle. The runtime columns run one Runtime with that many seats and a scripted provider that never waits: each seat makes 600 `project.read_file` calls in one run, so the work figures show Hull's own cost per turn with a growing transcript, not model latency or a real workload. The app was not driving seats in these runs. Memory is resident size from `ps`; CPU is process CPU time over the window. We have not measured other agent apps, so there is no comparison here.

## Why Hull

Agent teams work best with a clear structure: missions and slices, a lead you can think out loud with before anything reaches the team, and a team picked for each project. Good orchestration matters more than a heavy harness, so Hull puts that structure in one small Rust app instead of another TypeScript and Node stack.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) for issues, branch names, commits and pull requests. [GOAL.md](GOAL.md) is the source of truth and [docs/design/ia.md](docs/design/ia.md) describes every screen. Report security issues as described in [SECURITY.md](SECURITY.md).

### Repo map

| Crate | What lives there |
| --- | --- |
| [`crates/app`](crates/app) | The GPUI desktop app (`hull-app`): shell, sidebar, project home, seat view, inbox, composer, palette, theme tokens |
| [`crates/runtime`](crates/runtime) | The headless runtime every surface talks to, plus the `hull` command line |
| [`crates/core`](crates/core) | Shared domain types: ids, events, messages, user model, usage |
| [`crates/store`](crates/store) | SQLite storage for decisions, runs, routines, presence and the user model |
| [`crates/providers`](crates/providers) | OpenAI and Anthropic adapters, sign-in and routing |
| [`crates/mcp`](crates/mcp) | MCP client sessions, scoped to a project |
| [`crates/voice`](crates/voice) | Local voice transcription adapter |

Other folders include [`scripts`](scripts), with the build gate, signing and UI capture tools.

### Workflow

Pick an open GitHub issue and use `cargo check -p <crate>` while working. [CONTRIBUTING.md](CONTRIBUTING.md) covers checks and pull requests.

## Docs

- [Using Hull](docs/usage.md): tasks for work, Inbox, routines, commands and skills, hooks, MCP and the CLI
- [Changelog](CHANGELOG.md), [Decisions](DECISIONS.md) and [Architecture](docs/architecture.md)

## Credits

Hull is new code, not a fork. It learns from [Zed](https://zed.dev) and [Zeron](https://github.com/zeronsh/zeron) for the UI, [GPUI](https://www.gpui.rs) and [gpui-component](https://github.com/longbridge/gpui-component) for the framework, OpenRig for missions, slices and seats, [jcode](https://github.com/1jehuang/jcode) for a light Rust harness, Omnigel, Crews and Instant-SME for coordination ideas, and [Lucide](https://lucide.dev) for icons.

## Licence

Apache-2.0. See [LICENSE](LICENSE). Third-party notices ship inside each release app.
