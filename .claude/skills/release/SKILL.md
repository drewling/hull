---
name: release
description: Cut and publish a Hull release. Use whenever the owner says "release", "ship a release", "cut a build", "publish a version" or asks for the latest build on the Releases page.
---

# Release Hull

The Release workflow is the only thing that publishes to the GitHub Releases page. Main pushes never do. A release is a `v*` tag on main plus its `CHANGELOG.md` section.

1. **Pick the version.** `git fetch --tags origin`, then find the last release with `git describe --tags --abbrev=0 --match 'v*' origin/main`. During beta, increment the beta number. GitHub sorts same-day prerelease suffixes alphabetically, so follow `v0.1.0-beta.10` with `v0.1.1-beta.11` to clear `v0.1.0-beta.9`. After that, also increment the patch when the beta number gains a digit (for example, `v0.1.1-beta.99` to `v0.1.2-beta.100`). Leave beta only when the owner says so.
   To work on the next release, take its scope from the **Todo** column of the roadmap board (`gh project item-list 3 --owner drewling`), move each of those items to **In progress** on the board as you start, build those issues on the one `release/vX.Y.Z-…` branch, then cut the release.
2. **Update dependencies first.** The first commit of the release branch moves everything to its latest stable version, major versions included: Rust crates and `rust-toolchain.toml`, GPUI, GPUI Kit and sherpa-onnx with their patches (`vendor/` for sherpa-onnx; for a new GPUI or GPUI Kit release, branch `hull/vX.Y.Z` from its tag in drewling/gpui or drewling/gpui-kit, cherry-pick the previous branch's commits, drop what upstream now does, and point every `rev` in `[patch.crates-io]` at the new head, never force-pushing a pinned branch), `guide/`, and the pinned GitHub Actions. If one cannot move, the release PR says why.
3. **Write the changelog.** Read what the release branch adds since the last tag: `git log --format=%s <last>..HEAD` on that branch. Add a `## vX.Y.Z-… (YYYY-MM-DD) — Name` section at the top of `CHANGELOG.md` with `### New`, `### Improved` and `### Fixed` groups. Pick a playful one- or two-word name tied to the changes. The website and GitHub release title use it. Keep tags, PR titles and filenames unchanged. Write for users, not for the codebase: name things a user would notice, merge related PRs into one bullet, drop refactors, tests, CI and docs, and leave out empty groups. Do not mention the database upgrade; the workflow adds that line itself (step 6).
   List the issues the release delivers, including ones already closed. Check the issue descriptions against the shipped behavior. For a partial delivery, record what shipped and keep the remaining work in an open issue. Put the final issue list in the release PR body.
4. **Review and land it.** Open one draft `release/vX.Y.Z-…` PR titled `chore(release): vX.Y.Z-…` with the release's work and changelog section.
   - Ask one subagent to review the entire PR for architecture, missing or misused shared components, naming, code quality, unnecessary code and duplicate test coverage. Ask a second subagent to address the findings in maintainable commits on the same branch. Keep the smallest implementation that preserves the behavior and fits Hull's architecture.
   - Check agent access for changed features against AGENTS.md. Try the task from a fresh turn, including delegation when a different role owns it. Check the on-demand guides against the shipped behavior and inspect the prompt and tool schema diff for repeated instructions.
   - Run the one real-model check `GOAL.md` asks for, once, on the release branch's Dev build (`scripts/ui-capture/dev.sh build`) with the owner's default provider. It passes when the reply is `HULL-SMOKE-OK`; if it fails, report it and do not retry unchanged. The run uses a scratch data folder, so it cannot upgrade the installed app's database or renew its sign-ins:
     ```sh
     data=$(mktemp -d); host="$HOME/Library/Application Support/Hull"; cp "$host"/provider-*.json "$data"/ && scripts/scratch-credentials "$host" "$data" && HULL_DATA_DIR="$data" "$HOME/.hull-targets.noindex/dev-branch/signed/hull" -p 'Reply with only this token, with no punctuation or other text: HULL-SMOKE-OK'; rm -rf "$data"
     ```
   - Review the fixes yourself, run the required checks and personally exercise the changed tasks and closest existing interactions in signed Dev with cua-driver or computer use. Record the evidence and any remaining follow-ups. Mark the PR ready only when satisfied.
   - With the owner's authorization to publish, squash-merge once CI is green. The squash subject must stay `chore(release): vX.Y.Z-… (#N)`: main CI recognises it, builds the production app and CLI once for that commit beside the checks (the `release-build` job, artifact `release-app`), and the Dev build skips it.
   - If main CI still fails, land the fix with the same `chore(release): vX.Y.Z-…` squash subject. Only a commit with that subject gets a production build, and the tag must point at it. Tag after that run is green. The Release workflow reads the shipped issues from the PR merged as that commit, so the fix PR's body must repeat the release PR's `Issues:` line.
5. **Tag and publish.** Put one `Issues: #123, #456` line in the release PR body, or `Issues: none`. The workflow validates that reviewed list before publication, then links and closes it after publication. Tag the merge commit and run the workflow:
   ```sh
   gh run watch "$(gh run list -w 'Rust CI' -L 1 --json databaseId -q '.[0].databaseId')"   # the merge's CI, including its release build, must pass first
   git fetch origin main && git tag -a vX.Y.Z-… origin/main -m "Hull vX.Y.Z-…" && git push origin vX.Y.Z-…
   gh workflow run release.yml -f tag=vX.Y.Z-…
   gh run watch "$(gh run list -w Release -L 1 --json databaseId -q '.[0].databaseId')"
   ```
6. **Check the result.** The workflow fails if the tag is not on main, has no changelog section, or has no successful main CI run whose `release-app` artifact records this tag and commit and matches its checksums; it then signs and publishes those exact binaries, and a retry reuses the same artifact (kept 30 days). The run summary names the producing CI run and artifact digest. If `CURRENT_SCHEMA_VERSION` in `crates/store/src/lib.rs` changed since the last tag, it adds a notice that Hull upgrades the data and keeps a copy of the old database. Every schema change ships with a migration step (see `crates/store/README.md`). Check that `gh api 'repos/drewling/hull/releases?per_page=1' --jq '.[0].tag_name'` returns the new tag and that the public Releases page lists it first. Open the release, read the notes and confirm that the zip and `SHA256SUMS.txt` are attached. Confirm that each shipped issue is closed and links to this release. If issue updates fail after publication, retry the failed job and verify the affected issues. Give the owner the release link and identify any open follow-ups.

The in-app updater finds `Hull-$TAG-macos-arm64.zip` and `SHA256SUMS.txt` by those exact names, so do not rename them.

Never publish a release by hand with `gh release create`, and never edit or delete an earlier release.

## Continuing a release loop

After verifying publication, refresh the complete board with `gh project item-list 3 --owner drewling --limit 600 --format json`. Record unresolved improvements on the board. If work remains in the owner's requested scope, start a fresh session for the next release. Pass along the published tag and commit, remaining scope, authorization, stopping condition and this skill. Stop when the scope is complete. Never create a changelog-only release to keep a loop running.
