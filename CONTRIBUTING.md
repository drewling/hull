# Contributing to Hull

Thanks for helping. Hull is beta and macOS only, so expect things to move. [GOAL.md](GOAL.md) says what Hull does, [DECISIONS.md](DECISIONS.md) records the choices behind it and [docs/architecture.md](docs/architecture.md) shows how the crates fit together. Agents working in this repo also follow [AGENTS.md](AGENTS.md).

## Issues

- **Bug:** use the Bug report form. Include the Hull version (or commit), your macOS version and steps that reproduce it.
- **Idea:** use the Feature request form. Describe the problem before the solution.
- **Security:** do not open an issue. See [SECURITY.md](SECURITY.md).

Maintainers label issues by type (`bug`, `enhancement`, `documentation`) and area (`app`, `runtime`, `store`, `providers`, `mcp`, `voice`). `good first issue` marks small, self-contained work.

## Branches

Name branches `<type>/<short-topic>` in lowercase kebab-case, for example `fix/inbox-scroll-jump` or `feat/monthly-routines`. The type is one of the commit types below; release branches are `release/vX.Y.Z-…`. Branches are deleted when their PR merges.

## Commits and pull requests

Titles follow [Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary`.

- **Types:** `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `chore`.
- **Scopes:** a crate (`app`, `runtime`, `core`, `store`, `providers`, `mcp`, `voice`) or an area (`website`, `release`, `deps`).
- **Summary:** imperative, lowercase, no trailing period, and about what changes for the user where possible: `fix(app): keep the Inbox selection after answering`.

Keep each pull request to one focused change and fill in the template, including what the change deletes. PRs are squash-merged, so the PR title becomes the commit on `main`. Nobody pushes to `main` directly.

## Building and checking

On Apple silicon, install a Developer ID Application certificate with its private key in your login Keychain. Local builds and tests sign offline. If you have several matching identities, set `HULL_DEV_SIGN_IDENTITY` to the certificate fingerprint. Release builds always use the Hull team and request an Apple timestamp.

```sh
cargo run --release -p hull-app          # the app
cargo build --release -p hull-cli        # the hull CLI
scripts/test-ratio origin/main           # compare tracked Rust test and production lines (requires uv)
scripts/pre-push                         # formatting, whitespace and changed design assets
cargo nextest run -p hull-<crate>        # focused tests
scripts/measure-seats --check            # memory and CPU at 1, 5 and 20 seats against the baseline
```

Follow [docs/RUST.md](docs/RUST.md) for code and the shared components and `theme.rs` tokens for UI. For UI changes, add a screenshot from a real build to the PR.

Aim for at most one test line per two production lines across the workspace. The optional local report helps track progress. Share fixtures and combine scenarios that protect the same behavior. Preserve distinct failure paths. The count covers tracked Rust in `crates/`, including test helpers, evals and inline test items. It excludes examples, blank lines and comments. Stage new files before comparing.

Every pull request and every push to `main` runs lint and the full test suite on GitHub's Macs, signed with a certificate made for that job. Release builds also run on GitHub's Macs. Only the Release workflow can read the `release` environment's secrets, and only `main` can deploy to it: `DEVELOPER_ID_P12` (the Developer ID Application certificate as base64 .p12), `DEVELOPER_ID_P12_PASSWORD`, and an App Store Connect API key for notarization as `NOTARY_API_KEY` (the .p8 contents), `NOTARY_API_KEY_ID` and `NOTARY_API_ISSUER`. Dev builds run on a self-hosted Mac, only after changes land on `main`.

## Releases

Maintainers publish releases from a version tag on `main` with its [CHANGELOG.md](CHANGELOG.md) section. Nothing else is published to the Releases page.

## Licence

By contributing you agree that your work is licensed under [Apache-2.0](LICENSE).
