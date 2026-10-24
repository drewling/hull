# Slice 09 progress

## Built

- Added the `hull` binary in `hull-runtime`, using the same persistent Runtime facade and data directory as the app.
- Added `run`, `status`, `seats`, `seat <id> send|transcript|stop`, `projects`, `inbox`, `inbox answer`, and `--json` command parsing.
- `projects` returns the bounded Runtime project-list page, including `next_offset` when more results remain.
- `send` respects paused delivery and active human-control leases by persisting a held delivery. Automatic sends use `CreateTask` plus `Generate` with generated IDs and configured route/source inputs.
- `run` performs startup reconciliation, polls runtime wake and lifecycle state, supports optional idle shutdown, and drains cleanly on Ctrl-C.
- Fake-provider acceptance coverage verifies held delivery, automatic send, project listing, transcript content after Runtime reopen, and no provider redispatch after reopen.
- Added a Runtime host provider-route loader for `provider-routes.json`, with default route selection, OpenAI/Anthropic adapters, validated endpoints, and provider-specific credential lookup outside the config file. CLI host wiring is the next integration step.

## Known API follow-ups

1. Runtime host route configuration is available; the CLI must load it to remove `HULL_ROUTE_ID` and `HULL_ROUTE_SOURCE` selection.
2. The Runtime facade exposes due wakes and claim primitives, but no claim-backed dispatch admission. Add that Runtime/Store seam so `hull run` can dispatch due work safely.
3. The fast acceptance test reopens the Runtime in-process. Add the kill -9/resume end-to-end test against a real provider, keeping the fake-provider test as the fast one.

## Next

1. Wire the Runtime host route config into the CLI so provider route and source selection no longer depends on `HULL_ROUTE_*`.
2. Add claim-backed Runtime wake dispatch admission and wire `hull run` to it.
3. Add the real-provider kill -9/resume end-to-end acceptance test.
