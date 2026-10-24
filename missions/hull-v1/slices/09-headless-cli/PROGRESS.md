# Slice 09 progress

## Built

- Added the `hull` binary in `hull-runtime`, using the same persistent Runtime facade and data directory as the app.
- Added `run`, `status`, `seats`, `seat <id> send|transcript|stop`, `projects`, `inbox`, `inbox answer`, and `--json` command parsing.
- `projects` returns the bounded Runtime project-list page, including `next_offset` when more results remain.
- `send` respects paused delivery and active human-control leases by persisting a held delivery. Automatic sends use `CreateTask` plus `Generate` with generated IDs and configured route/source inputs.
- `run` performs startup reconciliation, polls runtime wake and lifecycle state, supports optional idle shutdown, and drains cleanly on Ctrl-C.
- Fake-provider acceptance coverage verifies held delivery, automatic send, project listing, transcript content after Runtime reopen, and no provider redispatch after reopen.
- Added a Runtime host provider-route loader for `provider-routes.json`, with default route selection, OpenAI/Anthropic adapters, validated endpoints, and provider-specific credential lookup outside the config file. CLI startup and sends load this host configuration, so route/source selection no longer depends on `HULL_ROUTE_*`.
- `run` dispatches due wakes with `Runtime::dispatch_wake`, using distinct generated claim and Generate command IDs, the configured default route/source, and a per-process holder. The Runtime validates authored task-input pins and preserves unavailable wakes for retry.
- Added explicit, user-authorized task execution-input pins backed by versioned, hash-verified JSON message artifacts. Wake dispatch validates input and route capabilities before claiming, then reuses the claimed owner fence for normal Generate admission and persists the wake/run atomically.
- Fake-provider acceptance coverage verifies missing input stays unclaimed and authored input reaches the provider, producing a persisted assistant transcript under one run owned by the target seat.

- Real-provider acceptance uses the configured Luna route at low effort with the authored prompt `hi`; it verifies one completed run and transcript survive SIGKILL, then restart does not redispatch the wake.
- Added `hull -p [PROMPT]` with optional stdin context, final-answer-only stdout, progress and tool-call output on stderr, and `--output-format stream-json` events with usage and cost. A fresh dedicated CLI seat is configured for automatic delivery; existing user pause or human-control state remains respected.
- Real-provider pipe acceptance used Luna at low effort with `hull -p hi`; stdout contained only `Hi! How can I help?` and progress stayed on stderr.

## Acceptance gaps

- Cross-slice Slice 04 release proof:
  - Proven: real Luna low OAuth run through `hull -p`; auth-type route-selection test passed.
  - Not proven: app streaming, takeover, typing guard, handback, and held replay. The release app cannot load the CLI-created project because its workspace root is null.

## Next

1. Take the next assigned slice.
