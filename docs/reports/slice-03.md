# Slice 03 foundation report

The foundation introduced the domain, SQLite Store, provider adapters, MCP transports, Runtime tool broker and lifecycle recovery. Slice status and current acceptance live in [Slice 03 progress](../../missions/hull-v1/slices/03-foundation/PROGRESS.md).

Historical proof covered local MCP fixtures, provider calls, cancellation, Store recovery and interrupted-turn behavior. It did not establish one combined real-provider flow with forced fallback and Store-recorded cost, remote production MCP, or manual macOS sleep/resume. Fixture results and estimated costs are not proof of those paths.

The Store rejects a second independent coordinator while a live owner holds its lock. Preserve run fencing, receipt replay, effect uncertainty and no duplicate dispatch across release, takeover and restart. Historical PR and measurement details remain in git history.
