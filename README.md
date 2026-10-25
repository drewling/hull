<p align="center">
  <img src="assets/icon/about.png" width="96" alt="Hull app icon">
</p>

<h1 align="center">Hull</h1>

<p align="center">
  A team of AI agents on your own Mac, in one small, fast Rust app.<br>
  You talk to one lead. The team does the work. Questions come back to one inbox.
</p>

<p align="center">
  <img src="assets/readme/hero.webp" width="100%" alt="A wooden boat hull half built on trestles in a quiet workshop, with its lines plans pinned to the wall behind it">
</p>

## Why it exists

In Tayo's words:

> As Dots, Grokbot, Claude Duet, and even the original voice mode in the ChatGPT app all start to be made, I started to explore OpenRig and then jcode together. I realized the real power is having:
>
> 1. A very structured approach to work, which I really liked about missions, slices, and OpenRig.
> 2. A team approach, where you've got an orchestrator you can talk to and talk about ideas, then figure out whether that idea is even good enough to pass on to the team.
> 3. Making sure teams are comprised of the people that make sense to be working on a certain project or set of tasks.
>
> Funnily enough, I think everyone's figuring this out at the same time. All the options I see out there are built in TypeScript or Node or something that feels inefficient to me. They also rely on harnesses that are inefficient and bloated. It seems pretty clear now that there's not a huge necessary benefit to any particular harness.
>
> Through proper team orchestration, there's a good chance you can get close enough. I feel like I've managed to achieve a lot with jcode, even though it's such a basic harness, just because it's in such an organized way.

So Hull is that idea built properly, as one app. It is written fully in Rust, including the agent harness, and it should cost very little to add one more seat to a team. It aims for the UI quality of Zed and Zeron, keyboard first, with a command palette from the start.

The parts that matter most, from [GOAL.md](GOAL.md):

- **Seats you can see.** Every agent in a project is a seat. You can watch what each one is doing, open its transcript or terminal, take over, and hand it back.
- **One decision inbox.** Questions from anywhere in the team land in one place, with who is asking, what is blocked, and the answer Hull thinks you would give.
- **A model of you that gets deeper, not longer.** Hull learns from the choices you make and the times you correct it. It rewrites a compact picture of how you decide instead of piling up rules.
- **Away mode.** Tell it you are away and it keeps things moving within limits you set, then gives you a short briefing when you are back.
- **Nothing lost.** Quitting, a crash or a sleeping laptop loses nothing. Idle seats shut down and come back with their state.

## What it looks like

<p align="center">
  <img src="assets/readme/home-light.webp" width="100%" alt="Hull project home in light mode: the sidebar lists the inbox, the Hull project and its four seats, and the main area shows two questions waiting for an answer and the seat roster">
</p>

<p align="center">
  <img src="assets/readme/home-dark.webp" width="100%" alt="The same project home in dark mode">
</p>

These are screenshots of the current release build, taken with `scripts/ui-capture` against a scratch data folder.

## Where it is today

Hull is pre-alpha and macOS only for now. It is not ready for daily use. The work is split into slices under [`missions/hull-v1`](missions/hull-v1/NOTES.md), and each slice's `PROGRESS.md` is the honest record.

Working now:

- The foundation: the runtime, storage that survives restarts, OpenAI and Anthropic providers with fallback, and MCP.
- The app shell in light and dark, with the command palette, the project sidebar, project home, and the seat view with its transcript and terminal tabs.
- Ad hoc work from the New work composer, without needing a mission.
- The decision inbox, with keyboard navigation and one-key accept.
- Routines, with next-run previews, pause, Run now and delete.
- "What Hull has learned", where you can inspect the user model, correct it and make it forget a source.
- The `hull` command line, including `hull -p` pipe mode for scripts.

In progress or not started:

- Taking over a seat and handing it back still needs its final proof in the release app.
- Catching up on routine runs missed while the Mac was asleep.
- Suggested answers in the inbox and letting the lead answer on its own.
- Away mode and the return briefing.
- Voice input. The microphone and model plumbing exist, but real speech recognition does not yet.
- The seat harness tools: editing, search, loop protection, context compaction and prompt caching.

## Build and run

You need macOS and Rust. The toolchain is pinned in `rust-toolchain.toml`, so `rustup` will fetch the right version.

```sh
git clone https://github.com/tayoonabule/hull.git
cd hull
cargo run --release -p hull-app
```

Build output goes to the shared target folder set in `.cargo/config.toml`. Change that path if you are not on the main development machine.

Hull keeps its data in `~/Library/Application Support/Hull`. To try it without touching that, pass a scratch folder:

```sh
cargo run --release -p hull-app -- --data-dir /path/to/scratch
```

Sign in to a provider with the `hull` command line:

```sh
cargo run --release -p hull-runtime --bin hull -- auth login openai
cargo run --release -p hull-runtime --bin hull -- auth status
```

The app and the command line share the same data, so once `hull` is built (it lands next to `hull-app` in the target folder) you can use it headless:

```sh
hull status
hull seats
hull -p "hi"
```

To package a `.app`, see `scripts/macos/package-app.sh`.

## Working on Hull

Start with [GOAL.md](GOAL.md) for what we are building and [PRODUCT.md](PRODUCT.md) for its shape. [docs/design/ia.md](docs/design/ia.md) describes every screen. [AGENTS.md](AGENTS.md) is how work gets done here, and [DECISIONS.md](DECISIONS.md) records the calls already made.

## Credits

Hull is new code, not a fork, but it learns a lot from other people's work:

- [Zed](https://zed.dev) and [Zeron](https://github.com/zeronsh/zeron) set the bar for the UI.
- [GPUI](https://www.gpui.rs) is the UI framework, with [gpui-component](https://github.com/longbridge/gpui-component) on top.
- OpenRig for missions, slices, seats, pods and how a team works.
- [jcode](https://github.com/1jehuang/jcode) for showing how light a Rust agent harness can be.
- Omnigel, Crews and Instant-SME for coordination and seat generation ideas.
- [Lucide](https://lucide.dev) for icons.

Third-party sources and licences are tracked in [docs/PROVENANCE.md](docs/PROVENANCE.md).

## Licence

There is no licence yet. The repository is private, and nothing here is licensed for reuse until that changes.
