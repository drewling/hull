<p align="center">
  <img src="assets/icon/about.png" width="88" alt="Hull app icon">
</p>

<h1 align="center">Hull</h1>

<p align="center">
  <strong>Run a team of AI agents on your Mac, from one fast native app.</strong><br>
  Talk to one lead. Watch every seat work. Answer the team's questions in one inbox.
</p>

<p align="center">
  <img src="assets/readme/hero.webp" width="100%" alt="The Hull project home in light mode, with active work and seeded questions in the Inbox.">
</p>

<p align="center"><sub>Screenshots use demo or seeded data. They show app UI, not live model output or real project data.</sub></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#where-it-is-today">Status</a> ·
  <a href="docs/usage.md">Using Hull</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#contributing">Contributing</a>
</p>

Hull is for people who already hand real work to AI agents and want to run several of them as a team instead of juggling terminals. It is written in Rust with [GPUI](https://www.gpui.rs), the framework behind Zed, for a fast native Mac app.

> [!NOTE]
> Hull is alpha and macOS only. It builds and runs, but important workflows remain in progress. See [Where it is today](#where-it-is-today).

## What you get

### Seats you can watch

Every agent in a project is a seat. Open its chat to follow the conversation and status. After connecting a provider, use the composer to request control and send messages.

<img src="assets/readme/seat.webp" width="100%" alt="The dark-mode Designer seat at rest, with no current task and provider sign-in needed to start work">

### One inbox for every question

When a seat needs you, the question lands in one inbox with who is asking and whether it blocks other work. Move with J and K and answer from the keyboard.

<img src="assets/readme/inbox.webp" width="100%" alt="The light-mode Inbox with seeded example questions, asker details, an answer field and two answer choices">

### Start work in a sentence

After signing in, press ⌘N, describe the task, and choose a project and seat or leave the seat on Auto. Small jobs need no mission.

<img src="assets/readme/composer.webp" width="100%" alt="The New Work composer with a typed request and a provider/model selected">

### A model of how you decide

Hull learns from the choices you make and the times you correct it, and keeps a short picture of your preferences instead of a growing pile of rules. You can read it, correct any line, or make it forget where a belief came from.

<img src="assets/readme/learned.webp" width="100%" alt="The What Hull has learned page in light mode, with learning controls and no saved beliefs yet">

### Keyboard first

Press ⌘K to find seats and app actions. In a project, it also finds prompt commands and skills. Choose an action to run it, or choose a command or skill to start work. See [Using Hull](docs/usage.md) for command and skill locations, saved work plans, shell behavior and Away-mode limits.

<img src="assets/readme/palette.webp" width="100%" alt="The command palette searching Settings, with actions to open settings or shortcuts">

The `hull` CLI shares the app's data. `hull -p` runs one prompt through a CLI seat and saves the run and transcript. See the [CLI guide](docs/usage.md#the-hull-cli) for setup and commands.

## Where it is today

Hull is built in slices under [V1](missions/hull-v1/NOTES.md) and [V2](missions/hull-v2/NOTES.md). Each slice's `PROGRESS.md` is the honest record of what works.

**Working now**

- Runtime, durable storage, OpenAI and Anthropic provider adapters, and MCP tools.
- The app in light and dark: sidebar, project home, one chat view for seat activity, and the command palette.
- New work from the composer, the decision inbox, routines (with next-run preview, pause, Run now and delete), and the "What Hull has learned" page.
- Saved seat work plans in the seat view and project home, plus project-scoped foreground and background shell tools in Runtime.
- The `hull` command line, including `hull -p` pipe mode.

**Still in progress**

- V1 app acceptance remains open for provider sign-in and fallback, routines (including missed-run recovery), Away return briefings, and live voice dictation. Seat takeover and hand-back are scheduled for removal; current controls remain until that change ships. Suggested Inbox answers and the full autonomy guardrail journey are not accepted yet.
- V2 has implementation increments, but no V2 slice has passed acceptance.
  - A provider/model change can be queued during a turn for the next turn. Restart, unavailable-route and race paths still need acceptance.
  - Agent-managed teams have early Runtime increments. End-to-end delegation, live sidebar and briefing updates, and workspace/restart proof remain open.
  - The planned single operator in the app Runtime, using the same Store, is not complete. App restart and next-start settlement remain unproven.

## Quick start

You need macOS and [rustup](https://rustup.rs). The toolchain (Rust 1.99.1) is pinned in `rust-toolchain.toml` and installs itself on first build.

```sh
git clone https://github.com/tayoonabule/hull.git
cd hull
export CARGO_TARGET_DIR=target
cargo run --release -p hull-app
```

> [!IMPORTANT]
> `CARGO_TARGET_DIR=target` uses the ignored local `target/` folder instead of the maintainer's machine-specific Cargo target path. Keep this shell setting for the Cargo commands below, or choose another writable target folder.

Hull stores its data in `~/Library/Application Support/Hull`. To try it without touching that, use a scratch folder:

```sh
cargo run --release -p hull-app -- --data-dir ~/hull-scratch
```

After launch, open **Settings → Providers** and sign in to OpenAI or Anthropic. Hull keeps provider credentials in the macOS Keychain. If you launched with `--data-dir`, use that same folder for the CLI.

Build the CLI separately. Set `HULL_DATA_DIR` only when you want it to use a non-default data folder. Use `./target/release/hull` if you have not added it to `PATH`:

```sh
cargo build --release -p hull-runtime --bin hull
export HULL_DATA_DIR=~/hull-scratch  # match --data-dir if you launched the app with one
./target/release/hull auth status  # show local credential-reference metadata
./target/release/hull status
./target/release/hull -p "hi"
```

`hull -p` runs one prompt through the CLI seat and saves its run and transcript in Hull's data. See [Using Hull](docs/usage.md#the-hull-cli) for the other commands and their effects.

On first launch, Hull has no project open. Choose a project folder, then press ⌘N, describe a first job, and send it. Hull creates a seat for that task.

## How it works

You talk to a project lead about an idea. Start a small task directly, or plan larger work as missions and slices. Seats work on assigned tasks, and anything that needs you comes back to the inbox. Your answers inform Hull's user model; suggested answers are not complete. Saved work plans keep a seat's steps visible in the seat view and project home. Runtime also includes a project-scoped shell tool for foreground and background work.

```mermaid
flowchart LR
    You((You)) <-->|ideas and answers| Lead
    Lead -->|work| S1[Seat: builder]
    Lead -->|work| S2[Seat: reviewer]
    Lead -->|work| S3[Seat: designer]
    S1 & S2 & S3 -->|questions| Inbox
    Inbox -->|you decide| You
    Inbox -->|your choices| Model[User model]
    Model -->|future suggestions| Inbox
```

Bigger work is planned as a mission split into slices, each with a written spec of what done means. The autonomy design, still being built, lets seats read, edit and run commands inside their project without asking. There is no ask-first list or per-action approval hold. Root checks, human takeover, cancellation and replay protection preserve the user's work.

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

Other folders: [`missions/hull-v1`](missions/hull-v1/NOTES.md) and [`missions/hull-v2`](missions/hull-v2/NOTES.md) hold the slices (each has a `SPEC.md` and a `PROGRESS.md`), [`docs/architecture`](docs/architecture) the runtime contracts, [`DECISIONS.md`](DECISIONS.md) the calls already made, and [`scripts`](scripts) the build gate, signing and UI capture tools.

### Workflow

Take the next step from a slice's `PROGRESS.md` and use `cargo check -p <crate>` while working. For the reviewed, staging-first PR and promotion workflow, see [AGENTS.md](AGENTS.md#how-work-flows).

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
