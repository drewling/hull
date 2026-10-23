# Slice 09 progress

## Built in this PR

- Added the `hull` binary in `hull-runtime`, using the same persistent Runtime facade and data directory as the app.
- Added `run`, `status`, `seats`, `seat <id> send|transcript|stop`, `projects`, `inbox`, `inbox answer`, and `--json` command parsing.
- `send` respects paused delivery and active human-control leases by persisting a held delivery. Automatic sends use `CreateTask` plus `Generate` with generated IDs and configured route/source inputs.
- `run` performs startup reconciliation, polls runtime wake and lifecycle state, supports optional idle shutdown, and drains cleanly on Ctrl-C.
- Added parser tests and a fake-provider acceptance test covering held delivery, automatic send, and persisted state after Runtime reopen.

## Known API follow-ups

1. Wire `projects` to the Runtime `list_projects(offset, limit)` facade once core-impl-2's project-list API lands on main.
2. Restart transcript-content verification is pending core-impl's agreed fix to persist the first Generate transcript message at sequence 0. Store paging currently rejects Generate output beginning at sequence 1. Do not synthesize a missing transcript entry in the CLI.
3. The host Runtime currently has no configured provider routes. `seat send` requires `--route` and `--source`, or `HULL_ROUTE_ID` and `HULL_ROUTE_SOURCE`, and succeeds only when the Runtime host has registered the matching route/provider.
4. The current Runtime facade exposes due wakes but no dispatch API. `hull run` observes due wakes without claiming or dispatching them. Add wake dispatch when the Runtime provides that operation.
5. The acceptance test reopens the same persistent Runtime store in-process. A process-level kill -9/restart test remains to be added.

## Next

1. Wire `projects` after the project-list facade lands.
2. Verify transcript reads after the Generate sequence fix lands.
3. Add configured route/provider bootstrapping and wake dispatch when the Runtime exposes the required host configuration and command APIs.
4. Add a process-level kill -9/restart acceptance test. Tayo: the end-to-end test with kill -9 and resume runs against a real provider (the fake-provider test stays as the fast one).
