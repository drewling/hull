<p align="center"><img src="assets/icon/about.png" width="88" alt="Hull app icon"></p>

# Hull

Hull is a native macOS app for running a team of AI agents. Open a project folder and tell the lead what you want done. The lead can assign work to other agents, called **seats**. Open a seat to follow its conversation or send a message. When someone needs a decision, the question comes back to your Inbox.

![Project home with active tasks, assigned seats and the number of questions waiting in Inbox](assets/readme/hero.webp)

*Screenshots show a signed development build from `55f443c27c` with sample project data.*

## Install the alpha

Use an Apple Silicon Mac running macOS 26 or later. Choose a version on the [Releases page](https://github.com/tayoonabule/hull/releases), download its macOS arm64 zip, extract `Hull.app` and move it to Applications. For releases that include `SHA256SUMS.txt`, download it beside the zip and run `shasum -a 256 -c SHA256SUMS.txt` before extracting. Development-signed alphas are unnotarized. Check the signing information for the version you download.

Before updating, quit Hull and back up `~/Library/Application Support/Hull`. Alpha builds can move an incompatible database aside and start with an empty one. The backup directory can also contain provider credentials, so keep it private.

## Run your first task

1. Open **Settings → Providers** and connect a provider.
2. Choose **Open folder** (⌘O), select a project, then press ⌘N to message its lead. Try “Review this project and tell me how to run its tests.”
3. Follow progress in the project sidebar. Press ⌘I to answer a question or ⌘K to find a seat, action or skill.

![Inbox showing a reviewer’s question, two suggested answers and a field for a custom reply](assets/readme/inbox.webp)

The [user guide](docs/usage.md) covers scheduled work, Away mode, skills, MCP servers and the [CLI](docs/usage.md#cli). See the [changelog](CHANGELOG.md) for updates since the last named release.

## Build and contribute

The source build uses Xcode with the Metal toolchain and [rustup](https://rustup.rs). Hull pins Rust in [rust-toolchain.toml](rust-toolchain.toml). The Cargo runner signs local launches with an Apple Development identity from your keychain. To run against a fresh data directory, use

```sh
git clone https://github.com/tayoonabule/hull.git
cd hull
cargo run --locked --release -p hull-app -- --data-dir "$(mktemp -d)"
```

Build the CLI with `cargo build --locked --release -p hull-cli`. To see its commands from the checkout, run `cargo run --locked --release -p hull-cli -- --help`.

The [architecture guide](docs/architecture.md) maps the Rust workspace. Start with the [contributor instructions](AGENTS.md) for tests and pull requests. The [product goals](GOAL.md), [design decisions](DECISIONS.md) and [app map](docs/design/ia.md) explain how Hull fits together.

Hull is licensed under [Apache-2.0](LICENSE). Its desktop interface uses [GPUI](https://www.gpui.rs), [gpui-component](https://github.com/longbridge/gpui-component) and [Lucide icons](crates/app/assets/seat/LICENSE).
