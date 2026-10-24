# Slice 09 progress

## Built

- Added the `hull` binary in `hull-runtime`, using the same persistent Runtime facade and data directory as the app.
- Added `run`, `status`, `seats`, `seat <id> send|transcript|stop`, `projects`, `inbox`, `inbox answer`, and `--json` command parsing.
- `projects` returns the bounded Runtime project-list page, including `next_offset` when more results remain.
- `send` respects paused delivery and active human-control leases by persisting a held delivery. Automatic sends use `CreateTask` plus `Generate` with generated IDs and configured route/source inputs.
- `run` performs startup reconciliation, polls runtime wake and lifecycle state, supports optional idle shutdown, and drains cleanly on Ctrl-C.
- Fake-provider acceptance coverage verifies held delivery, automatic send, project listing, transcript content after Runtime reopen, and no provider redispatch after reopen.
- Added a Runtime host provider-route loader for `provider-routes.json`, with default route selection, OpenAI/Anthropic adapters, validated endpoints, and provider-specific credential lookup outside the config file. CLI host wiring is in progress.
- Added explicit, user-authorized task execution-input pins backed by versioned, hash-verified JSON message artifacts. Wake dispatch validates input and route capabilities before claiming, then reuses the claimed owner fence for normal Generate admission and persists the wake/run atomically.
- Fake-provider wake acceptance verifies missing input stays unclaimed and authored input reaches the provider, producing a persisted assistant transcript under one run owned by the target seat.

## Known API follow-ups

1. Runtime host route configuration is available; the CLI must load it to remove `HULL_ROUTE_ID` and `HULL_ROUTE_SOURCE` selection.
2. Runtime now exposes claim-backed wake dispatch with task-input pin verification; wire `hull run` to dispatch due work through it.
3. The fast acceptance test reopens the Runtime in-process. Add the kill -9/resume end-to-end test against a real provider, keeping the fake-provider test as the fast one.

## Next

1. Finish CLI host route loading and wire `hull run` to Runtime wake dispatch so route/source selection no longer depends on `HULL_ROUTE_*`.
3. Add the real-provider kill -9/resume end-to-end acceptance test.
