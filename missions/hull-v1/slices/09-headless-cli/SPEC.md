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

Runs in the chain right after slice 04 (mission order 45), before 05.

## Intent

The harness already lives in `hull-runtime`. Today only `hull-app` (GPUI) can start it. Add a small CLI so Hull runs headless, scripts and agents can drive it, and QA can test the real product path without a window. Same process, same facade. No daemon, no localhost RPC, no second harness (see docs/architecture/README.md).

## Mini-requirements

1. New `hull` binary (crate `hull-cli`, or a bin in `hull-runtime`, whichever adds fewer dependencies) that calls the same command and query facade the app uses. No logic duplicated from the app.
2. Commands: `hull run` (start the runtime headless, honor idle shutdown and wake), `hull seats` (list with live status), `hull seat <id> [transcript|send|stop]`, `hull projects`, `hull inbox` (list and answer), `hull status`. `--json` on every command.
3. Respects the typing guard: `send` into a seat a human is operating is held, same as automatic messages.
4. Same persistence and resume as the app: kill -9 `hull run`, restart, seats resume.
5. At least one end-to-end test drives a seat through the CLI against the fake provider, and the app and CLI share the facade tests.
6. Later slices add their CLI surface in the same PR as the feature (routines, away mode). No separate CLI PRs.

## Proof contract

- [ ] `hull run`, `hull seats --json`, `hull seat <id> send` work end to end headless, including resume after kill -9. fmt, clippy, test green.
- [ ] Review approved, merged to main.
