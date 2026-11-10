# hull-runtime

The one async facade and agent harness for the app and the headless `hull` CLI.

- Entry: [src/lib.rs](src/lib.rs); CLI in [cli.rs](src/cli.rs) and [bin/hull.rs](src/bin/hull.rs).
- Allowed deps: `hull-core`, `hull-store`, `hull-providers`, `hull-mcp`, `hull-voice`. It never
  re-exports Store types.
- Run order: validate and commit the run, stream, admit the effect against cancellation, record the
  result or unknown, commit terminal state.
- Tools: [tools.rs](src/tools.rs), [tool_dispatch.rs](src/tool_dispatch.rs); footprint runner in
  [examples/footprint.rs](examples/footprint.rs).
- Trap: persist cancellation before signalling tokens, and never hold a lock across `.await`.
  A cancelled future does not prove the work stopped.
