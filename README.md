<p align="center">
  <img src="assets/icon/about.png" width="88" alt="Hull app icon">
</p>

<h1 align="center">Hull</h1>

<p align="center">
  <strong>Run a team of AI agents on your Mac, from one fast native app.</strong><br>
  Talk to one lead. Watch every seat work. Answer the team's questions in one inbox.
</p>

<p align="center">
  <picture><source media="(max-width: 600px)" srcset="assets/readme/builder-narrow.webp"><img src="assets/readme/demo.webp" width="100%" alt="Hull on a shop checkout project: read what Builder did, open the briefing of what is waiting, choose an answer to a question, send it, then jump anywhere with the palette."></picture>
</p>

<p align="center"><sub>Product frames composed in FigCraft from the Hull design, using a sample project.</sub></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#why-hull">Why Hull</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="#where-it-is-today">Status</a> ·
  <a href="https://drewling.github.io/hull/docs/">User guide</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#contributing">Contributing</a>
</p>

Hull is for people who already hand real work to AI agents and want to run several of them as a team instead of juggling terminals. It is written in Rust with [GPUI](https://www.gpui.rs), the framework behind Zed, for a fast native Mac app.

> [!NOTE]
> Hull is beta and macOS only. It builds and runs, but some workflows are still in progress. See [Where it is today](#where-it-is-today).

## What you get

### Seats you can watch

Every agent in a project is a seat. Open its chat to follow the conversation and status. After connecting a provider, use the composer to message the seat.

<picture><source media="(max-width: 600px)" srcset="assets/readme/builder-narrow.webp"><img src="assets/readme/hero.webp" width="100%" alt="Builder’s conversation in the Shop checkout project: it reads the charge code, edits two files and reports the fix, with the five seats in the sidebar."></picture>

### One inbox for every question

When a seat needs you, the question lands in one inbox with who is asking and whether it blocks other work. Move with J and K and answer from the keyboard.

### Start work in a sentence

Press ⌘N to open Hull chat, or the project's lead chat when a project is open. Describe the task and send it. In a project's lead chat the composer also offers Run now and Schedule. Small jobs need no mission.

<img src="assets/readme/root-delegation.webp" width="100%" alt="Hull delegates a release-notes check to Reviewer, who replies in the same conversation with two gaps: the Away fix and the MCP sign-in change are missing.">

### A model of how you decide

Hull learns from the choices you make and the times you correct it, and keeps a short picture of your preferences instead of a growing pile of rules. You can read it, correct any line, or make it forget where a belief came from.

### Away and return

Turn on Away so Hull can handle ordinary decisions. When you return, a briefing shows what happened and what still needs you.

<img src="assets/readme/away.webp" width="100%" alt="The While you were away briefing lists the question still waiting for a response, then the updates since you left, each with the seat behind it.">

### Keyboard first

Press ⌘K to find seats and app actions. In a project, it also finds prompt commands and skills. Choose an action to run it, or choose a command or skill to start work. See [user guide](https://drewling.github.io/hull/docs/skills-and-commands/) for command and skill locations, hooks, MCP and the CLI.

<img src="assets/readme/palette.webp" width="100%" alt="The command palette over Builder’s conversation, listing the seats and actions that match the search “re”.">

The `hull` CLI shares the app's data. `hull -p` runs one prompt through a CLI seat and saves the run and transcript. See the [CLI guide](https://drewling.github.io/hull/docs/cli/) for setup and commands.

## Why Hull

Hull is for one project with a standing team of agents. You talk to one lead, which adds seats and hands out the work, and every question from any seat lands in one inbox. Turn on Away and Hull answers the ordinary ones using a profile of how you decide, which you can read and correct, then briefs you when you are back. It is open source, runs on your Mac and works with [any of these providers](#repo-map). The app, every seat and `hull -p` share one agent loop.

How it differs from the tools people compare it with:

- **Claude Code agent teams** run in your terminal or tmux panes, with one fixed lead. The feature is experimental and off by default. Hull keeps the team in one window, gives each seat its own provider and model, and reopens where you left off after a restart. [More](https://drewling.github.io/hull/compare/claude-code-agent-teams.html)
- **Claude Code Projects** is a hosted Anthropic service: a coordinator starts a thread per task, usually a cloud session on its own branch. Hull is a local app that works with any provider.
- **Conductor, Orca and T3 Code** drive other agent programs, such as Claude Code and Codex, and can give each task its own Git worktree. Hull runs its own agent loop. Seats share a checkout by default, and the lead can give a seat its own Git worktree. You review the branches in your Git client and answer the whole team’s questions in one inbox. [More](https://drewling.github.io/hull/compare/conductor.html)
- **cmux** is a native Mac terminal for running agent programs side by side, with notifications when one needs attention. Hull is not a terminal: it runs the agents itself, and their questions arrive in one inbox where you can answer them or let Away handle them.

Agent teams work best with a clear structure: missions and slices, a lead you can think out loud with, and a team picked for each project. Hull puts that structure in one small Rust app instead of another TypeScript and Node stack.

## Privacy

Hull has no telemetry. It runs its bundled Cua Driver with Cua's telemetry turned off. Hull itself connects only to:

- the providers you set up and the MCP servers you add;
- web search and fetch when an agent uses them: the model's own search, a search key you added, or else Firecrawl's free keyless tier;
- GitHub, to check for and download Hull updates (release builds only), to download Cua Perception once, and for skill sources you add;
- the Parakeet dictation model download, only when you ask for it.

Seats can also run shell commands, which reach whatever those commands reach. Provider keys and sign-ins stay in `credentials.json` in the data folder, readable only by you (mode 0600).

## Where it is today

Hull is a beta macOS app. It is built mostly by a team of AI agents run by its author. [GOAL.md](GOAL.md) describes the app. The [Hull roadmap](https://github.com/orgs/drewling/projects/3/views/1) shows what’s in progress and what’s next.

## Quick start

Install with [Homebrew](https://brew.sh):

```sh
brew install --cask drewling/tap/hull
```

Or download the latest `Hull-*-macos-arm64.zip` via [Download for Mac](https://drewling.github.io/hull/), unzip it and open Hull. You need Apple silicon and macOS 26 or later. Releases are signed with Developer ID and notarized by Apple (beta.11 onward); see [Download and start](https://drewling.github.io/hull/docs/#download-and-start) for the first launch. Hull keeps itself up to date.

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

After launch, open **Settings → Providers** and sign in with ChatGPT or Claude, or add an API key. Hull keeps provider credentials in `credentials.json` in its data directory, readable only by you.

Build the CLI separately. The commands below use the default app data directory. If you launched with `--data-dir ~/hull-scratch`, set `HULL_DATA_DIR=~/hull-scratch` before running them. If `hull` is not on `PATH`, use `./target/release/hull`, or `~/.hull-target/release/hull` when `scripts/setup-dev` configured the shared target. With a custom `CARGO_TARGET_DIR`, use `$CARGO_TARGET_DIR/release/hull`:

```sh
cargo build --release -p hull-cli
./target/release/hull auth status  # show local credential-reference metadata
./target/release/hull -p "hi"    # starts a project here if this folder has none
./target/release/hull status
```

`hull -p` runs one prompt through the CLI seat and saves its run and transcript in Hull's data. See [CLI guide](https://drewling.github.io/hull/docs/cli/) for the other commands and their effects.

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

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) for issues, branch names, commits and pull requests. [GOAL.md](GOAL.md) is the source of truth and [docs/design/ia.md](docs/design/ia.md) describes every screen. Report security issues as described in [SECURITY.md](SECURITY.md).

### Repo map

| Crate | What lives there |
| --- | --- |
| [`crates/app`](crates/app) | The GPUI desktop app (`hull-app`): shell, sidebar, project home, seat view, inbox, composer, palette, theme tokens |
| [`crates/runtime`](crates/runtime) | The headless runtime every surface talks to, plus the `hull` command line |
| [`crates/core`](crates/core) | Shared domain types: ids, events, messages, user model, usage |
| [`crates/store`](crates/store) | SQLite storage for decisions, runs, routines, presence and the user model |
| [`crates/providers`](crates/providers) | Provider adapters, sign-in and routing: ChatGPT and Claude sign-in; OpenAI, Anthropic and OpenRouter API keys; any OpenAI-compatible API, with presets for Ollama, LM Studio, Groq, DeepSeek, Together and Gemini |
| [`crates/mcp`](crates/mcp) | MCP client sessions, scoped to a project |
| [`crates/voice`](crates/voice) | Local voice transcription adapter |

Other folders include [`scripts`](scripts), with the build gate, signing and UI capture tools.

### Workflow

Pick an open GitHub issue and use `cargo check -p <crate>` while working. [CONTRIBUTING.md](CONTRIBUTING.md) covers checks and pull requests.

## Docs

- [User guide](https://drewling.github.io/hull/docs/): tasks for work, Inbox, routines, commands and skills, hooks, MCP and the CLI
- [Changelog](CHANGELOG.md), [Decisions](DECISIONS.md) and [Architecture](docs/architecture.md)

## Credits

Hull is new code, not a fork. It learns from [Zed](https://zed.dev) and [Zeron](https://github.com/zeronsh/zeron) for the UI, [GPUI](https://www.gpui.rs) and [gpui-component](https://github.com/longbridge/gpui-component) for the framework, OpenRig for missions, slices and seats, [jcode](https://github.com/1jehuang/jcode) for a light Rust harness, Omnigel, Crews and Instant-SME for coordination ideas, and [Lucide](https://lucide.dev) for icons.

## Licence

Apache-2.0. See [LICENSE](LICENSE). Third-party notices ship inside each release app.
