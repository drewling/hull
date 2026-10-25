<p align="center">
  <img src="assets/icon/about.png" width="88" alt="Hull app icon">
</p>

<h1 align="center">Hull</h1>

<p align="center">
  <strong>Run a team of AI agents on your Mac, from one fast native app.</strong><br>
  Talk to one lead. Watch every seat work. Answer the team's questions in one inbox.
</p>

<p align="center">
  <img src="assets/readme/hero.webp" width="100%" alt="The Hull app window over a soft teal, blue and violet gradient. The sidebar lists the inbox, the Hull project and its four seats. The project home shows two questions waiting for you and the seat roster.">
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#where-it-is-today">Status</a> ·
  <a href="docs/usage.md">Using Hull</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#contributing">Contributing</a>
</p>

Hull is for people who already hand real work to AI agents and want to run several of them as a team instead of juggling terminals. It is written fully in Rust with [GPUI](https://www.gpui.rs), the framework behind Zed, so it starts fast and stays light with many agents running.

> [!NOTE]
> Hull is pre-alpha and macOS only. It builds and runs, but it is not ready for daily use yet. See [Where it is today](#where-it-is-today).

## What you get

### Seats you can watch

Every agent in a project is a seat. Open one to read its transcript or its terminal, live, while it works. Seats are read-only until you take control.

<img src="assets/readme/seat.webp" width="100%" alt="A seat view in dark mode: the Builder seat's transcript, with Transcript and Terminal tabs and an Observing, read-only bar with a Take control button">

### One inbox for every question

When a seat needs you, the question lands in one inbox with who is asking and whether it blocks other work. Move with J and K and answer from the keyboard.

<img src="assets/readme/inbox.webp" width="100%" alt="The decision inbox: two questions on the left, and on the right the selected question, who asked it, an answer field and two answer choices">

### Start work in a sentence

Press ⌘N, say what you want, and choose the project and seat, or leave the seat on Auto. No mission or setup needed for small jobs.

<img src="assets/readme/composer.webp" width="100%" alt="The New work composer open over the project home, with a typed request">

### A model of how you decide

Hull learns from the choices you make and the times you correct it, and keeps a short picture of your preferences instead of a growing pile of rules. You can read it, correct any line, or make it forget where a belief came from.

<img src="assets/readme/learned.webp" width="100%" alt="The What Hull has learned page, listing beliefs with their confidence and sources">

### Keyboard first

Press ⌘K to search seats, app actions, project commands and skills. Choose an action to run it, or select a prompt command or skill to start work. App actions show their shortcuts. See [Using Hull](docs/usage.md) for command and skill locations, saved work plans, background shell behavior and current Away-mode limits.

<img src="assets/readme/palette.webp" width="100%" alt="The command palette open over the project home, with a search field and actions listed with their shortcuts">

There is also a `hull` command line that shares the app's data, so you can check status or run a one-off task from scripts.

## Where it is today

Hull is built in slices under [`missions/hull-v1`](missions/hull-v1/NOTES.md). Each slice's `PROGRESS.md` is the honest record of what works.

**Working now**

- Runtime, storage that survives quitting and crashes, OpenAI and Anthropic providers with fallback, and MCP tools.
- The app in light and dark: sidebar, project home, seat view with transcript and terminal, and the command palette.
- New work from the composer, the decision inbox, routines (with next-run preview, pause, Run now and delete), and the "What Hull has learned" page.
- Saved seat work plans in the seat view and project home, plus project-scoped foreground and background shell tools in Runtime.
- The `hull` command line, including `hull -p` pipe mode.

**Not there yet**

- Taking control of a seat and handing it back still needs its final check in the release app.
- Suggested answers in the inbox, the complete Away switch and return briefing, and end-to-end proof of autonomy guardrails. Unattended work defaults to 20 tool rounds per seat followed by one tools-off final response. The limit is a saved per-seat Runtime setting; no app screen or CLI command changes it yet.
- Catching up on routine runs missed while the Mac was asleep.
- Voice input. The plumbing exists, real speech recognition does not.
- Seat tools for editing, search, loop protection, context compaction and prompt caching.

## Quick start

You need macOS and [rustup](https://rustup.rs). The toolchain (Rust 1.99.1) is pinned in `rust-toolchain.toml` and installs itself on first build.

```sh
git clone https://github.com/tayoonabule/hull.git
cd hull
cargo run --release -p hull-app
```

> [!IMPORTANT]
> `.cargo/config.toml` points the build folder at the main development machine (`/Users/light/.hull-target`). On your own machine, edit `target-dir` there or run with `CARGO_TARGET_DIR=target`.

Hull stores its data in `~/Library/Application Support/Hull`. To try it without touching that, use a scratch folder:

```sh
cargo run --release -p hull-app -- --data-dir ~/hull-scratch
```

Then sign in to a model provider. Hull uses your existing ChatGPT or Claude sign-in and keeps the session in the macOS Keychain:

```sh
cargo build --release -p hull-runtime --bin hull
export HULL_DATA_DIR=~/hull-scratch      # same folder as the app
hull auth login openai                   # or: hull auth login anthropic
hull auth status
```

`hull` is in your Cargo target folder under `release/`. Once you are signed in:

```sh
hull status        # projects, seats and open questions
hull seats
hull -p "hi"       # one task, printed to stdout
```

On first launch Hull opens an empty project. Press ⌘N, type a first job and send it. Hull creates a seat for it.

## How it works

You talk to a lead about an idea. When it is worth doing, the lead hands it to the seats on that project's team. Seats work on their own, and anything that needs a person comes back to your inbox. Every answer you give also teaches the user model, which Hull will use to suggest answers (not built yet). Saved work plans keep a seat's steps visible across the seat view and project home. The Runtime also includes a project-scoped shell tool for foreground and background seat work.

```mermaid
flowchart LR
    You((You)) <-->|ideas and answers| Lead
    Lead -->|work| S1[Seat: builder]
    Lead -->|work| S2[Seat: reviewer]
    Lead -->|work| S3[Seat: designer]
    S1 & S2 & S3 -->|questions| Inbox
    Inbox -->|you decide| You
    Inbox -->|your choices| Model[User model]
    Model -->|suggested answers| Inbox
```

Bigger work is planned as a mission split into slices, each with a written spec of what done means. The autonomy design, still being built, lets seats read, edit and run commands inside their project without asking. They stop and ask only before spending money, sending anything client-facing, or doing irreversible harm outside the project.

## Why Hull

Agent teams work best with a clear structure: missions and slices, a lead you can think out loud with before anything reaches the team, and a team picked for each project. Good orchestration matters more than a heavy harness, so Hull puts that structure in one small Rust app instead of another TypeScript and Node stack.

## Contributing

Read [AGENTS.md](AGENTS.md) first. It covers how work flows, building, tests and PRs. [GOAL.md](GOAL.md) is the source of truth, [PRODUCT.md](PRODUCT.md) is the product shape, and [docs/design/ia.md](docs/design/ia.md) describes every screen.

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

Other folders: [`missions/hull-v1`](missions/hull-v1/NOTES.md) holds the slices (each has a `SPEC.md` and a `PROGRESS.md`), [`docs/architecture`](docs/architecture) the runtime contracts, [`DECISIONS.md`](DECISIONS.md) the calls already made, and [`scripts`](scripts) the build gate, signing and UI capture tools.

### Workflow

1. Take the next step from a slice's `PROGRESS.md`.
2. Check while you work with `cargo check -p <crate>`.
3. Before a PR, run clippy and tests for the crates you touched:
   ```sh
   scripts/cargo-gate cargo clippy -p <crate> --all-targets -- -D warnings
   scripts/cargo-gate cargo test -p <crate>
   cargo fmt
   ```
4. Open one PR per working piece of the app. The title says what a person can now do, for example `feat(app): Projects now show their seats in the sidebar`. UI PRs attach light and dark screenshots from `scripts/ui-capture`.
5. Update the slice's `PROGRESS.md` in the same PR. One review, then merge.

## Docs

- [Using Hull](docs/usage.md): command palette, prompt commands and skills, saved plans, project shell and Away-mode status
- [Architecture](docs/architecture/README.md): runtime, durability, terminal, user model, autonomy, voice
- [Decisions](DECISIONS.md) and [ADRs](docs/adr)
- [Conventions](docs/CONVENTIONS.md)
- [Third-party sources and licences](docs/PROVENANCE.md)

## Credits

Hull is new code, not a fork. It learns from [Zed](https://zed.dev) and [Zeron](https://github.com/zeronsh/zeron) for the UI, [GPUI](https://www.gpui.rs) and [gpui-component](https://github.com/longbridge/gpui-component) for the framework, OpenRig for missions, slices and seats, [jcode](https://github.com/1jehuang/jcode) for a light Rust harness, Omnigel, Crews and Instant-SME for coordination ideas, and [Lucide](https://lucide.dev) for icons.

## Licence

No licence yet. The repository is private and nothing here is licensed for reuse until that changes.
