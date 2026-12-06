# Working on Hull

[GOAL.md](GOAL.md) defines the capabilities, [DECISIONS.md](DECISIONS.md) records binding decisions and the [alpha audit](docs/alpha-audit.md) tracks unfinished work. The live FigCraft file **Hull · Product design** is the UI specification.

## Product and safety

- Hull chat, project leads, seats and the CLI share one agent loop, tool registry, store and transcript. Agents manage the team. The manual team control is provider/model per seat.
- Alpha has no schema migrations. Preserve a recognized older database as a backup and tell the user. An interrupted run ends as Interrupted and never resumes itself.
- Away triage becomes Ready only after its exact successful post-tool hook. Recheck Away and the decision at claim time. Keep manual answers available.
- Keep secrets out of commits, transcripts, logs and URLs. Use scratch data, HOME and TMPDIR for tests. Retry credential failures after credentials change or the user acts.
- Open agent-supplied paths and HTTP(S) links on user action. Sanitize control and bidi characters and refuse executables. Third-party design references are for study. Never copy GPL app code.

## Implementation

Follow the [Rust rules and invariants](docs/RUST.md) and [crate boundaries](docs/architecture.md). Use shared components and theme tokens. Apply the shared glass primitive only where FigCraft specifies glass. Build a single path and surface errors unless the product goals call for a fallback. Controls need hover, pressed and focus states, keyboard paths and icon-only tooltips.

Review UI changes on a signed Dev build with scratch data. Include the frame or capture and say what you observed. The [capture guide](scripts/ui-capture/README.md) documents the offscreen renderer's limits. Maintainers use the figcraft-ui-ux skill and the workspace's private join link to work in the live file.

## Tests and pull requests

- Work from the intended checkout. Verify it with `git rev-parse --show-toplevel`. Maintainer worktrees live under `~/.openrig/worktrees/`.
- Test behavior through Runtime APIs or view actions. Use `hull_runtime::testing::ScriptedProvider` and deterministic waits. GPUI tests scroll with `simulate_event`, measure `debug_bounds` on a `debug_selector`, and mutate through `window.update` with a live `VisualTestContext`.
- Run the signed suite with `scripts/test` (requires cargo-nextest and an Apple Development identity). For a focused run, use a package filter such as `scripts/test -E 'package(hull-store)'`. Run `scripts/pre-push` and check what you changed before pushing.
- Submit changes to main through a focused pull request with a conventional title. Describe what was removed, explain net additions, and report skipped checks. Add a user-facing changelog entry for product changes. Squash after review as appropriate to the task. Preserve unique work when cleaning up worktrees.

## Releases

Collect user-visible changes under **Unreleased** in the [changelog](CHANGELOG.md). When cutting a version, move its entries to a heading such as `## [0.2.0-alpha.1]` in a release PR and keep an empty Unreleased section for the next change. After merge, tag that commit with the matching `v` prefix. Run the **Release** workflow from main with the tag as input. Its GitHub Release uses the reviewed entries, a signed macOS archive and a SHA-256 checksum.

The [main branch ruleset](.github/rulesets/main.json) requires a pull request and its Changelog check. After the workflow lands, a repository admin can import the file under Settings → Rules → Rulesets on a supported GitHub plan.

Alpha tags ending in `-alpha.N` use Apple Development signing. Other version tags use Developer ID and require the signing identity and notary profile configured on the release runner.
