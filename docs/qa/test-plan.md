# Hull test plan

This plan defines how checks grow with the implementation. Keep tests deterministic and local by default. Each slice adds checks for its promised behavior; the CI workflow runs formatting, Clippy, workspace targets, and doctests on macOS once the root `Cargo.toml` exists. Until then, it is a no-op only when no tracked Cargo manifest exists; tracked manifests without a root workspace manifest fail fast.

## Layout

- **Unit tests:** keep close to the implementation in each crate's `src/` modules. Cover domain invariants, parsing, state transitions, policy decisions, and error paths without network, disk-global state, or real provider credentials.
- **Integration tests:** put crate-level public-contract tests in `crates/<crate>/tests/`. Use temporary directories for persistence and subprocesses only where process behavior is part of the contract. Shared deterministic fixtures belong in the smallest owning crate's test support, not in a new cross-cutting test framework.
- **End-to-end tests:** exercise a real user flow through the public app or harness boundary. Use fake providers and local test servers by default. Keep tests requiring a real provider or external MCP service explicitly opt-in, with credentials from the environment and no secrets in logs. Record one manual/credentialed result for the foundation proof contract rather than making ordinary CI depend on external availability.
- **CI:** macOS is the required platform for the first release. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets`, and `cargo test --workspace --doc`. Keep the job bounded with a timeout and cancel superseded runs for the same PR/ref. Add an OS matrix only when cross-platform support is in scope.

## Deterministic harness and provider tests

Use fake provider implementations with scripted responses, delays, rate limits, transport errors, and usage/cost metadata. Assert the observable transcript/event sequence, tool call/result sequence, cancellation behavior, selected fallback provider, final result, and recorded cost. Keep small golden fixtures for canonical event/transcript output and provider-fallback scenarios. Compare structured values where possible; use text snapshots only for stable serialization, normalize nondeterministic IDs/timestamps, and require intentional snapshot updates in review.

Golden tests prove the deterministic contract, not model quality or a live vendor integration. Test provider adapters separately with canned HTTP responses. Keep real-provider smoke tests opt-in and redacted.

## Persistence, restart, and idle lifecycle

Use a temporary project directory and a child process for the crash/resume integration test. Start a task, wait until a durable checkpoint is observable, terminate the child abruptly, relaunch against the same directory, and assert the same task resumes from persisted state without repeating completed side effects. Also cover truncated/incomplete last writes and clean shutdown. For idle shutdown/wake, use an injected clock and a fake seat process so the test does not sleep for wall-clock time. A separate manual test may validate actual OS sleep/wake behavior on macOS.

## GPUI UI snapshots and screenshots

Test view state and keyboard/action behavior at the smallest testable UI boundary. For visual regression, render deterministic fixtures at fixed window size, scale factor, theme, and fonts. Compare focused component snapshots for stable controls and capture end-to-end screenshots for each named screen/state required by the slice. Store reviewed baselines beside the UI tests, use a documented update command, and attach screenshots plus review notes to the slice proof. Do not make a single pixel-perfect full-window golden the only UI test: platform font/rendering changes make it noisy. Exercise command palette keyboard navigation, seat takeover/handback, and the typing guard as behavior tests in addition to screenshots.

### Pre-merge screenshot gate

For any PR that changes visible app output, the screenshots come before the merge, not after. Run [`docs/scripts/ui-capture`](../scripts/ui-capture/README.md) against the PR head. It captures the native window at any time, with no idle wait, no focus change and no movement of the owner's windows. The only requirement is an unlocked screen. Put the light and dark before (origin/main) and after (PR head) captures inline in the PR body next to the pinned reference, on the realistic default fixture. The designer builds the PR head, grades the running app against the slice brief checklist and leaves a GitHub review. Rows are Pass, Fail or Not graded. There is no Partial. A Fail row blocks merge unless the lead logs an accepted limit. Full rules: the slice-04 PLAN, "UI merge gate". Fixed-fixture component snapshots stay the regression check. The capture gate is the quality check, and it can fail a PR whose tests all pass.

## Per-PR local gate

CI runs the full workspace on every PR. Seats do not repeat that locally for every change. Before pushing, run only what the change touches, on the pinned toolchain:

- `python3 docs/scripts/cargo-gate cargo fmt --all -- --check`
- `python3 docs/scripts/cargo-gate cargo clippy -p <crate> --all-targets -- -D warnings` and `python3 docs/scripts/cargo-gate cargo test -p <crate> --all-targets` for each touched crate, plus any crate that depends on a changed public API
- Use the repository's single Rust 1.99 toolchain for touched-crate checks. There is no second 1.88 gate or lower-version support promise.

The workspace declares Rust 1.99 in the root manifest and pins Rust 1.99.1 in `rust-toolchain.toml`. There is no separate MSRV toolchain gate. The full workspace run (`--workspace` fmt, Clippy, tests and doctests) is the lead's pre-merge check and CI's job. A seat runs it only for a change that touches shared manifests, the lockfile or a crate most of the workspace depends on. The build-load rules below still apply.

## Merger checklist

Whoever runs the merge also cleans up in the same step, because each worktree holds 6 to 33 GB of `target/` and merged ones piled up to 29.

1. Merge the PR once CI is green and every required review is on the exact head.
2. Run `git worktree remove <path>` for that PR's worktree. If it has uncommitted changes, ask the owning seat first.
3. Delete the local branch with `git branch -D <branch>`. The remote branch goes with the merge.
4. Run `docs/scripts/mission-status` on fresh main and commit the result as `chore: sync mission status`.

Review worktrees follow the same rule. Reuse one per seat and delete its `target/` after each review.

## Mission and plan status workflow

The merger runs `docs/scripts/mission-status` on fresh main after each merge and commits its generated changes as `chore: sync mission status`. Do not hand-tick SPEC proof boxes. Every new PR includes `Plan item: <slice>/<id>`; new scope adds the item to that slice's PLAN.md in the same PR. [Mission status workflow](../scripts/mission-status.md) explains the committed snapshot, activation boundary, historical mappings and exact commands. Mission status is a plain merger-run script, not a CI gate. Optional local `--check` compares with the committed snapshot only. CI remains fmt, clippy, tests and doctests.

## Slice-to-check map

| Slice | Contract evidence | Automated checks |
|---|---|---|
| 01 Research and spec | Required source/research files, recommendations and licence notes, independent completeness review | Repository-content check for required files; link/source and licence checklist reviewed against `SPEC.md`. Research quality and reviewer completeness remain human-reviewed. |
| 02 Architecture | ADRs, workspace builds, domain model covers `GOAL.md` requirements 1–12 | `cargo fmt`, Clippy, workspace compile/tests; domain unit tests for optional mission/slice and ad-hoc tasks; serialization round trips and event contract tests. Reviewer maps domain coverage to each GOAL requirement. |
| 03 Foundation | Harness task/tool flow, provider selection/fallback and cost, MCP stdio/streamable HTTP, persistence/resume, idle shutdown/wake | Fake-provider golden and fallback tests; adapter protocol tests; local MCP server integration tests; kill/restart subprocess test; injected-clock idle lifecycle tests. Credentialed provider and real external MCP smoke evidence is opt-in/manual. |
| 04 UI and seat view | Keyboard-first shell, command palette, all seat states, transcript/terminal, takeover/handback, typing guard, measured performance, reviewed screenshots | UI state/action tests; typing-guard concurrency test; deterministic GPUI component snapshots and screen/state screenshot set; startup and frame-time benchmark with recorded thresholds. |
| 05 Doing the work | Ad-hoc and slice task routing, escalated decision answer, scheduled routine waking dormant seat, remote-ready inbox design | Public-flow integration tests for ad-hoc and slice-bound work; decision escalation/answer-routing test; injected-clock scheduler wake test; event-contract test for inbox delivery boundary. |
| 06 User model | Compact rewritten model, learns corrections, warm-start import, proposed/self-answered decisions with review log | Size-cap property test across repeated updates; correction-weighting fixtures; importer tests with scrubbed fixtures; held-out evaluation harness reporting accuracy and confidence calibration without asserting an invented target. |
| 07 Autonomy | Away-mode policy, never-without-asking enforcement, accurate return briefing | Simulated away-period integration test; table-driven denial/hold tests for irreversible and external actions; briefing reconstructed and compared with the event log. |
| 08 Voice | Voice input, push-to-talk/dictation in inputs, measured latency/accuracy, reviewed UX | Audio fixture tests for transcription and insertion; push-to-talk state/action tests; fixed corpus latency/accuracy benchmark; screenshots/review notes. Keep hardware/microphone checks as a documented macOS manual smoke test. |

The checks above are derived from each current slice `SPEC.md`. For GOAL.md requirements 1–12 traceability, use [the architecture validation map](../architecture/validation.md#goal-traceability-and-future-concrete-checks); this slice map complements it. The manifest guard is temporary scaffolding: the separately assigned workspace PR must remove the guard and step conditions so CI runs unconditionally once the root workspace is introduced. If tracked nested `Cargo.toml` files appear before a root workspace manifest, CI fails rather than passing as a no-op. Future slices that change their contract should update the relevant maps alongside implementation and proof evidence.

## Current CI references

Checked 2026-10-21. The workflow pins `actions/checkout` v7.0.1 to `3d3c42e5aac5ba805825da76410c181273ba90b1` and the third-party `actions-rust-lang/setup-rust-toolchain` v2.0.0 to `ecabd13d1c56bd1345c230e542e9144811ad706f`. Both action refs carry version comments in the workflow. The Rust setup action installs stable and enables Cargo dependency/build caching; no separate cache action is needed. CI has a 30-minute job timeout and cancels superseded runs per PR/ref.

- GitHub Actions documentation, **Dependency caching reference**: https://docs.github.com/en/actions/using-workflows/caching-dependencies-to-speed-up-workflows (accessed 2026-10-21).
- `actions/checkout` v7.0.1 official release/tag: https://github.com/actions/checkout/releases/tag/v7.0.1 (accessed 2026-10-21).
- `actions-rust-lang/setup-rust-toolchain` v2.0.0 official release/tag and README: https://github.com/actions-rust-lang/setup-rust-toolchain/releases/tag/v2.0.0 and https://github.com/actions-rust-lang/setup-rust-toolchain (accessed 2026-10-21).

## Build load rules for seats (2026-10-21)

Several seats building at once pushed host load above 200 and starved CI and the daemon. Rules:
- Set `CARGO_BUILD_JOBS=4` at most, and `2` while another build is running.
- One heavy Cargo command (test, Clippy, check or docs) at a time outside CI. Serialize every local Cargo invocation through `python3 docs/scripts/cargo-gate cargo ...`; it uses a kernel advisory lock on `/tmp/hull-cargo.lock`. The lock file is persistent and must not be removed, because waiters lock the same inode.
- Do not start a build while host load is above 60. GitHub Actions runner processes are outside the local seat mutex and do not own its lock.
- If `/tmp/hull-cargo.lock` is a directory from the retired mkdir protocol, verify no local Cargo work is active before removing that legacy directory once. The gate refuses to reinterpret or remove it automatically.

## Integration bugs: read the reference first (2026-10-22)

When a seat hits an integration bug (auth 401, protocol or stream parse errors, a request shape the provider rejects), read the working reference source before probing or retrying. jcode (`/Users/light/Documents/GitHub/jcode`) has the provider and auth code that already works, and OpenRig (`/Users/light/Documents/GitHub/openrig`) has the team and queue code. Read them to learn how a request or flow works, then write Hull's own version and probe only the difference. Never copy their credentials, client identity or files into Hull's runtime.


## Proof evidence must be immutable
When judging a slice item with `rig proof judge`, cite only files under `proof/` or `docs/reports/` and merged PR refs. Never cite living docs such as `PROGRESS.md` or `status.yaml`: the judgment pins the file hash, so a later edit marks the proof "evidence missing or changed" and the slice drops back to not ready (this happened to slices 01 and 02 after #98).


## Obvious defaults
Obvious defaults: when a choice has a clear modern open-source default (icons, fonts, small crates, formats), the seat picks the current maintained option, checks the licence and latest release, records the decision in `DECISIONS.md`, preserves required legal notices once, and proceeds. There is no per-item PROVENANCE or per-PR learned-from step. Do not wait for the owner. Escalate only for paid or irreversible choices, or ones that change product direction.


## Reference repos are study-only
jcode, OpenRig and Zed are for study. Hull code must not read their files or env (`~/.jcode`, `JCODE_HOME`, `~/.openrig`), call their binaries at runtime, or send their client identity (user agents, system prompts, headers). The "read the reference source first" rule above means read to learn, then build Hull's own version. This is a rule for authors and reviewers, not a CI check.

Retracted evidence: `docs/qa/live-provider-proof.md` and the slice 03 report rows citing it used a Jcode-owned credential and borrowed client identity. They are unedited because judgments pin their hashes. The newer Hull-credential evidence in the retained item 1 report supersedes that retraction. A future item 1 judgment must cite the new Hull-credential live proof and the retained item 1 report.
