# Slice 03 acceptance map and fixture plan

Status: acceptance design, not test results. Workspace PR #12 merged to `main` at 2026-10-21 05:12:04Z (merge commit `597b37f`). The foundation public-interface document, `docs/architecture/foundation-interfaces.md`, is not present on `origin/main` as of 2026-10-21 05:13Z. Do not claim Slice 03 behavior is implemented or verified from this plan.

## Acceptance map

| Slice 03 proof item | Concrete check and evidence | Planned location | Current constraint |
| --- | --- | --- | --- |
| Headless end-to-end: create project and seat, run a task with a tool call, exercise provider failure/fallback, record cost | `foundation_e2e` drives the public harness/runtime boundary with a scripted fake provider. Assert persisted project and seat, streamed events, tool request/result, a failed first provider followed by the configured fallback, final task result, and cost attributed to both seat and mission. A separate ignored `live_provider_smoke` uses an already-configured local provider identity and performs a minimal opt-in request. It must never print credentials or response headers. | `crates/runtime/tests/foundation_e2e.rs`; provider-specific adapter conformance in `crates/providers/tests/`; `crates/providers/tests/live_provider_smoke.rs` | Do not write calls against guessed APIs. Add/enable once `docs/architecture/foundation-interfaces.md` defines the public entry points. The live test stays `#[ignore]` and is not run in ordinary CI. No paid live call is part of this QA task. |
| Crash/restart and idle shutdown/wake tests pass; CI green | A child-process recovery test writes a durable checkpoint, is terminated abruptly, and is relaunched against the same temporary project directory. Assert recovery resumes the same task without replaying completed effects. An injected fake clock advances past the configured idle threshold, verifies shutdown, then wakes the seat and checks state. CI evidence is the passing macOS workflow for the acceptance PR and workspace. | `crates/runtime/tests/restart_resume.rs`; `crates/runtime/tests/idle_shutdown.rs` | Keep the kill target isolated in a child process. Use a deterministic checkpoint signal, not sleep-based timing. These tests depend on the store/runtime lifecycle contract and remain ignored until the interface document defines those calls. |
| Independent review approved, PRs merged to main, DECISIONS.md updated | This is release/process evidence, not a unit test. Confirm independent approval and merge for the workspace and foundation PRs; verify the required CI checks; inspect the Slice 03 decision-log changes and link the resulting proof in the slice record. | PR review/CI and `DECISIONS.md`; `missions/hull-v1/slices/03-foundation/PROOF.md` | Cannot be satisfied by a local test or this document. Lead/reviewer acceptance remains required. |

The first row's deterministic fake-provider E2E is the routine test. The real-provider smoke is supplemental credentialed evidence, not a substitute for deterministic fallback/cost assertions. Slice 03 also requires MCP support: the fake stdio MCP process below verifies protocol behavior locally; record a separate real local MCP-server run as proof when the MCP adapter is available. Do not depend on a remote service for ordinary CI.

## Fixture and support layout

Keep helpers crate-local under `crates/<owner>/tests/support/`, following `docs/qa/test-plan.md`'s rule that shared deterministic fixtures live in the smallest owning crate's test support. Do not add a workspace-wide test framework or modify implementation-owned `crates/*/src/` files.

- **Provider transport and harness, runtime/provider tests:** scripted events for text/tool-call streams, delayed chunks, cancellation, usage/cost metadata, HTTP 429, HTTP 5xx, and a never-completing response. Give the hang fixture an explicit cancellation/timeout path so tests cannot hang CI. Assert chosen fallback and no duplicate tool side effect.
- **MCP stdio, MCP integration tests:** a small child executable implementing the agreed MCP handshake and tool-list/call exchange over stdio. Add deterministic cases for malformed input, unsupported protocol version, server exit, and cancellation. This is a local protocol fixture; separately verify against a real local MCP server before claiming the SPEC's real-server proof.
- **Crash/resume, runtime/store integration tests:** a child-process test mode using a temporary project directory and an explicit checkpoint-ready signal. The parent sends `SIGKILL` only to that child, confirms abnormal termination, then launches a fresh child to inspect recovery. Never kill the test runner or rely on a fixed wall-clock delay.
- **Idle shutdown/wake, runtime tests:** injected clock plus fake seat-process controller. Advance time synchronously and assert shutdown/wake transitions and durable state. Do not sleep for the idle interval.
- **Live provider smoke:** `#[ignore]` by default, no credentials in command-line arguments, logs, panic messages, snapshots, or test output. Require configured existing local auth, print only a redacted pass/fail summary, and keep this out of standard CI. The test must not be run unless the authorized environment and no-spend constraint are established.

## Interface and ignore policy

`docs/architecture/foundation-interfaces.md` is a prerequisite for tests that call foundation APIs. Once it lands, use its exact public entry points and update this map if its ownership or call boundaries differ. Until then, do not fabricate signatures or touch implementation sources. Any compile-ready test that depends on an interface explicitly marked unwritten in that document must use `#[ignore = "...; see docs/architecture/foundation-interfaces.md"]` and name the missing interface in the ignore reason. Keep the test compiling against whatever interfaces are actually present. Remove the ignore only after the interface is implemented and the assertion passes.

## Verification record

- 2026-10-21: Read Slice 03 `SPEC.md` and `docs/qa/test-plan.md` on current `origin/main`.
- 2026-10-21 05:10Z: Initial check found workspace PR #12 open and no Cargo manifest on then-current `origin/main`.
- 2026-10-21 05:12:04Z: Workspace PR #12 merged as `597b37f`; current `origin/main` contains the root and crate manifests, and Rust CI passed on the PR.
- 2026-10-21 05:13Z: `docs/architecture/foundation-interfaces.md` is not on `origin/main`; architect reports it is pending.
- No Rust acceptance tests have been run or claimed by this document.
