---
id: OPR.99.0.17.9
slice: 09-headless-cli
mission: hull-v1
status: active
stage: wip
created: 2026-10-23
intent: "A `hull` command line binary over the existing runtime command and query facade, so the harness runs headless and every product capability can be driven and checked without the UI."
depends_on: ["OPR.99.0.17.4"]
---

# Slice 09: Headless CLI

Runs in numeric order, after slice 08 (mission order 90).

## Intent

The harness already lives in `hull-runtime`. Today only `hull-app` (GPUI) can start it. Add a small CLI so Hull runs headless, scripts and agents can drive it, and QA can test the real product path without a window. Same process, same facade. No daemon, no localhost RPC, no second harness (see docs/architecture/README.md).

## Mini-requirements

1. New `hull` binary (crate `hull-cli`, or a bin in `hull-runtime`, whichever adds fewer dependencies) that calls the same command and query facade the app uses. No logic duplicated from the app.
2. Commands: `hull run` (start the runtime headless, honor idle shutdown and wake), `hull seats` (list with live status), `hull seat <id> [transcript|send|stop]`, `hull projects`, `hull inbox` (list and answer), `hull status`. `--json` on every command.
3. Respects the typing guard: `send` into a seat a human is operating is held, same as automatic messages.
4. Same persistence and resume as the app: kill -9 `hull run`, restart, seats resume.
5. At least one end-to-end test drives a seat through the CLI against the fake provider, and the app and CLI share the facade tests.
6. Later slices add their CLI surface in the same PR as the feature (routines, away mode). No separate CLI PRs.
7. Pipe mode: `hull -p "<prompt>"` runs one task and exits. Stdin: with a prompt arg, piped stdin is context (`git diff | hull -p "review this"`), with no prompt stdin is the prompt. stdout gets only the final answer, progress and tool calls go to stderr. `--output-format stream-json` emits one JSON event per line (`turn.started`, `tool_call`, `message`, `turn.completed`, `error`) with usage and cost on the last. Headless never prompts interactively. Missing credentials or required input produce an honest unavailable/error result, not an approval hold. Work is unlimited unless an explicit per-seat turn limit is configured; a configured limit ends with one tools-off landing call. Exit codes `0` success, `1` failure, `3` turn limit hit. Reference: `codex exec`, `claude -p`, `opencode run`.
8. Polish, low priority, do last: the browser page after `hull auth login` (the OAuth callback in `providers/src/adapters/openai_siwc.rs` and `anthropic_oauth.rs`) is plain text, "Hull sign-in received. Return to Hull." Make it a small, good-looking, self-contained page in Hull's look (logo, which provider signed in, "you can close this tab"), one shared page for both providers, no external assets. Must not change the sign-in flow or leak the code or state into the page.

## Proof contract

- [x] KEEP: end to end through the CLI. Resume after kill -9 SIMPLIFY to one check. Run 3 Nov 2026 on staging 592b0483b release, scratch store: `hull run` started, `kill -9` stopped it, `hull seats --json` still listed the seat, and `hull seat <id> send --route haiku --effort low "hi"` (real Haiku) returned a reply and the transcript held it. `send` while `hull run` is up fails with "could not open the Hull Store" (one process owns the Store, by design). `hull run`, `hull seats --json`, `hull seat <id> send` work end to end headless, including resume after kill -9. fmt, clippy, test green.
- [ ] CUT: review and merge follow the PR policy in AGENTS.md. Review approved, merged to main.
