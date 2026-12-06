# Architecture

Hull is one Rust harness presented by a native macOS app and the headless `hull`
CLI. Product capability is in [GOAL.md](../GOAL.md). Code rules and safety
invariants are in [RUST.md](RUST.md).

## Crates

```
hull-core <- hull-store, hull-providers, hull-mcp <- hull-runtime <- hull-app, hull-cli
hull-core <- hull-voice <- hull-app, hull-cli
```

`hull-core` holds domain values and validation. `hull-store` is the synchronous
SQLite authority. `hull-providers`, `hull-mcp`, and `hull-voice` adapt external
systems. `hull-runtime` owns the asynchronous harness and is the API for both
surfaces. `hull-app` is the GPUI viewport and `hull-cli` is the headless binary.
The dependency rules are enforced by `scripts/check-deps`. Its permitted edges
also allow Runtime to use Voice, though it does not currently do so.

Each crate's README identifies its entry point and boundary. Start from
`crates/runtime/src/lib.rs` for behavior shared by the app and CLI.

## Runtime and persistence

- A data directory has one SQLite store and one owning process. A second opener
  fails on the store lock.
- Store work is synchronous. Runtime moves it off the async executor with
  `spawn_blocking`.
- A current Hull schema is opened directly. A recognized older schema is moved
  aside as a backup before a fresh store is created. An unrecognized file is
  rejected.
- Hull chat, project leads, seats, and the CLI all use the same Runtime tool,
  transcript, and run path. An interrupted process marks an in-flight run
  interrupted and never replays an uncertain tool call. A crash can lose only
  the in-flight turn.

## App boundary

The app renders Runtime projections and sends Runtime intents. It owns visual
state such as selection, scroll position, focus, and microphone capture. It does
not own orchestration, retries, or operational queues, and it does not name
Store types. See the [app map](design/ia.md) for navigation and interaction patterns.
Hull's branded loading spinner animates by default and is static for reduced
motion and increased contrast. Use toolkit widgets elsewhere.

## Performance budgets

These are accepted targets, not evidence. Record measurements on a release app
with a real Runtime. Missing measurement is not a pass, and a miss requires
investigation rather than relabeling the target.

| Metric | Target |
| --- | --- |
| Cold launch to usable shell | median under 2 s, no observed startup stall |
| Main-thread work per demanded frame | p95 5 ms, p99 8.3 ms |
| Scroll at 60 Hz | at most 1% missed frames, no stall over 100 ms |
| Scroll input to visible update | p95 50 ms, p99 100 ms |
| Local command and selection feedback | p95 100 ms, p99 200 ms |
| Extra UI RSS over Runtime | median 64 MiB at 1 idle seat, 128 MiB at 20 active, peak 256 MiB at 100-seat render stress |

## Checks worth running

`scripts/test` runs the signed Rust suite. `scripts/check-deps` validates crate
edges. `scripts/ui-capture` provides deterministic UI scenarios. The footprint
runner takes five interleaved samples at 1, 5, and 20 durable seats and records
first usable frame, SQLite-open, RSS, and idle CPU. Build the release app, then
run `HULL_SCRATCH_DIR=/tmp/hull-footprint cargo run --locked -p hull-cli --example footprint -- --app-bin "${CARGO_TARGET_DIR:-$HOME/.hull-target}/release/hull-app"`.
