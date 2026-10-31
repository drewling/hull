# Slice 09 progress

## Current state

Slice 09 still depends on Slice 10 cap integration and headless acceptance proof. The Runtime supports an opt-in persisted per-seat tool-round limit for unattended generations; without an explicit limit, work is unlimited. An explicitly limited run gets one bounded tools-off landing call after its configured tool rounds. User-to-seat messages remain unlimited. The Slice 10 loop-protection follow-ups remain open.

## Built

- Added the `hull` binary in `hull-runtime`, using the same persistent Runtime facade and data directory as the app.
- Added `run`, `status`, `seats`, `seat <id> send|transcript|stop`, `projects`, `inbox`, `inbox answer`, and `--json` command parsing.
- `projects` returns the bounded Runtime project-list page, including `next_offset` when more results remain.
- `send` respects paused delivery and active human-control leases by persisting a held delivery. Automatic sends use `CreateTask` plus `Generate` with generated IDs and configured route/source inputs.
- `run` performs startup reconciliation, polls runtime wake and lifecycle state, supports optional idle shutdown, and drains cleanly on Ctrl-C.
- Fake-provider acceptance coverage verifies held delivery, automatic send, project listing, transcript content after Runtime reopen, and no provider redispatch after reopen.
- Added a Runtime host provider-route loader for `provider-routes.json`, with default route selection, OpenAI/Anthropic adapters, validated endpoints, and provider-specific credential lookup outside the config file. CLI startup and sends load this host configuration, so route/source selection no longer depends on `HULL_ROUTE_*`.
- OAuth sends now preflight for a missing saved sign-in before admitting a run. The CLI reports actionable login guidance and keeps the saved request retryable without reading credentials, sending a provider request, or publishing a partial assistant answer. OpenAI host tests cover missing-profile, route-mismatch, and unreadable-metadata cases; the CLI regression covers a missing profile. Focused CLI and error-classification tests, strict Runtime Clippy, and the full Runtime suite passed in the worktree based on merged head `3e4c2c35`; no live-provider call was made.
- `run` dispatches due wakes with `Runtime::dispatch_wake`, using distinct generated claim and Generate command IDs, the configured default route/source, and a per-process holder. The Runtime validates authored task-input pins and preserves unavailable wakes for retry.
- Added explicit, user-authorized task execution-input pins backed by versioned, hash-verified JSON message artifacts. Wake dispatch validates input and route capabilities before claiming, then reuses the claimed owner fence for normal Generate admission and persists the wake/run atomically.
- Fake-provider acceptance coverage verifies missing input stays unclaimed and authored input reaches the provider, producing a persisted assistant transcript under one run owned by the target seat.

- Real-provider acceptance uses the configured Luna route at low effort with the authored prompt `hi`; it verifies one completed run and transcript survive SIGKILL, then restart does not redispatch the wake.
- Added `hull -p [PROMPT]` with optional stdin context, final-answer-only stdout, progress and tool-call output on stderr, and `--output-format stream-json` events with usage and cost. A fresh dedicated CLI seat is configured for automatic delivery; existing user pause or human-control state remains respected.
- Real-provider pipe acceptance used Luna at low effort with `hull -p hi`; stdout contained only `Hi! How can I help?` and progress stayed on stderr.
- `hull -p hi --output-format stream-json` now includes the signed-in providers' observed response rate-limit windows in `turn.completed`. One real low-effort Luna run through the signed Hull binary returned request, token, and project-token windows with `used_fraction` and reset time all unknown because the response had no recognized rate-limit headers. This is observed request-rate data, not plan or subscription quota.
- #562 CLI one-shot proof (2026-10-25): with a fresh scratch Store and real `HOME`, `hull -p hi --output-format stream-json` auto-created the native CLI seat and completed on both the configured Luna and Haiku routes. Luna replied `Hi! What can I help you with?`; Haiku replied `Hi! What can I help you with today?`. Logs: `~/.jcode/scratch/slice07-live/luna-work-start-real-home-retry-2314.log` and `~/.jcode/scratch/slice07-live/haiku-work-start-real-home.log`. The Luna run used signed binary SHA-256 `f99ff3ddcea411534031638c8bb10022ed7dc44342eacbd27cc2edabf236e787`, built from main `39fc5469`, with codesign verification passing. This proves CLI pipe one-shot start with native-seat creation, not `hull work create`.

- `hull -p` and `hull run` disable macOS Keychain UI only for the command lifetime, using overlapping-safe leases that restore the prior process policy. A Keychain access denial now fails promptly with a safe instruction to unlock Keychain or approve Hull access, without exposing credential data.
- Host Runtime always registers the `skill` tool when `HOME` is unset. Project skills remain discoverable and loadable; model context explains that user-level skills are unavailable, and a missing skill request returns the actionable `HOME` reason. Covered by the host-registration test, Runtime metadata/body flow, and missing-`HOME` behavior test.

## Acceptance gaps

The SPEC proof and review boxes remain open. Core-impl owns CLI proof and main-lead owns slice acceptance.

- Reconcile the existing SIGKILL and fake-provider evidence with the required headless `run`, `seats --json` and `seat send` journey on the acceptance head, including restart without redispatch. Complete the required fmt, Clippy, tests, review and merge evidence.
- Reconcile Slice 10 loop-cap integration with the SPEC's opt-in per-seat limit and tools-off landing behavior. Do not infer acceptance from the existing one-shot proof.

The following non-blocking proof/diagnostic nits remain open:

## Open nits

- Anthropic output-limit diagnostics corrected on 2026-10-29: text and tool `max_tokens` stops preserve Usage followed by typed `MaxTokens`, without dispatching partial tools or committing a partial assistant answer. Actual CLI dispatch retains the saved-task recovery instructions and reports the output limit instead of an invalid response. Adapter fixtures passed 3/3; corrected CLI regression, strict all-target Clippy and full Providers/Runtime suites passed at `b0db60de` (task `869076b1fl`). Caller caps, the existing 4096 default, and effort are unchanged; no explicit thinking budget is configured. Anthropic documents [output-limit stops](https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons) separately from [thinking/effort guidance](https://platform.claude.com/docs/en/build-with-claude/thinking-steering-and-cost). No new real-provider proof. App transcript completion diagnostics remain with UI2's separate consumer work; this is not App acceptance.
- Verified 2026-10-28 against current `origin/main` `f375d838` (test candidate built from merged worktree HEAD `ba402781aa0376a977c10ec53a6ff401a576b0b2`): an isolated CLI subprocess with `HOME` set to a unique temporary directory invoked the Shell tool to print `$HOME`; the fake provider's second request contained that exact output. Two provider requests, no real credentials. Candidate SHA-256 `890f47c029cef1a467d741a1ae5d90e60a6b2681f66505c15a594163e2a4f287`; isolated data directory `/Users/light/.jcode/scratch/hull-cli-home-e2e-Aj6xoG/data`. This closes the child HOME propagation nit for the tested CLI/Shell path.
- The successful Luna one-shot did not change the copied or source `provider-auth.json` file metadata. Confirm whether token refresh was unnecessary, stored elsewhere, or should update the scratch copy; do not infer a refresh from the successful reply.

## Next

Optional reference for any future interactive CLI: [Ratatui](https://github.com/ratatui/ratatui), a Rust terminal UI library. This is a reference only, not a dependency or a commitment to build a TUI.

1. Take the next assigned slice.
2. Check headless Keychain behavior on the next macOS acceptance run without modifying saved credentials.
