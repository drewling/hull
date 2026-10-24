# Slice 09 progress

## Built

- Added the `hull` binary in `hull-runtime`, using the same persistent Runtime facade and data directory as the app.
- Added `run`, `status`, `seats`, `seat <id> send|transcript|stop`, `projects`, `inbox`, `inbox answer`, and `--json` command parsing.
- `projects` returns the bounded Runtime project-list page, including `next_offset` when more results remain.
- `send` respects paused delivery and active human-control leases by persisting a held delivery. Automatic sends use `CreateTask` plus `Generate` with generated IDs and configured route/source inputs.
- `run` performs startup reconciliation, polls runtime wake and lifecycle state, supports optional idle shutdown, and drains cleanly on Ctrl-C.
- Fake-provider acceptance coverage verifies held delivery, automatic send, project listing, transcript content after Runtime reopen, and no provider redispatch after reopen.

## Known API follow-ups

1. The host Runtime currently has no configured provider routes. `seat send` requires `--route` and `--source`, or `HULL_ROUTE_ID` and `HULL_ROUTE_SOURCE`, and succeeds only when the Runtime host has registered the matching route/provider.
2. The current Runtime facade exposes due wakes but no dispatch API. `hull run` observes due wakes without claiming or dispatching them. Add wake dispatch when the Runtime provides that operation.
3. The fast acceptance test reopens the Runtime in-process. Add the kill -9/resume end-to-end test against a real provider, keeping the fake-provider test as the fast one.

## Next

1. Add a configured host route/provider path when the Runtime host exposes the required configuration.
2. Add wake dispatch when the Runtime exposes that operation.
3. Add the real-provider kill -9/resume end-to-end acceptance test.
