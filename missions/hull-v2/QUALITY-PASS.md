# Quality pass

The quality pass is ongoing. Slice progress files own feature status and acceptance. Check current source before continuing; historical measurements and PR evidence remain in git history.

## Remaining work

- Extend live projections where needed without losing independent freshness, error handling or safe cursor acknowledgement.
- Finish named actions, consistent loading/empty/error states and theme tokens across screens.
- Improve actionable errors and redacted diagnostics, remove reachable production panics, and address blocking async work without claiming detached operations are cancellable.
- Verify provider authentication, streaming, tools, usage and cancellation across adapters.
- Simplify avoidable hot-path work and large production modules while preserving behavior. Measure performance changes rather than inferring wins from file size.
- Review lint suppressions, reconcile documentation with the running app, and complete native UI acceptance.
- Continue footprint work, including desktop workload, MCP accounting, credential and project isolation, and combined seat reuse and cleanup. Existing partial measurements do not establish GOAL footprint acceptance.

See [mission progress](PROGRESS.md) and the relevant slice for current priorities and open proof. Preserve active work and existing review and safety boundaries.
