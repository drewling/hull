# Repository cleanup

The October 2026 Store test cleanup consolidated overlapping replay and transcript-fencing scenarios. Retained coverage protects usage revision, duplicate receipts, stale owners, transcript sequence and original run fencing across release, takeover and reopen. Broader cleanup was not established by that change. Historical details are in git history.

## Runtime refresh (2026-11-04)

Refreshed against `main` at `3ede33c98`. The inline `public_project_write_uses_staged_store_protocol_and_returns_before_next_turn` test still duplicated public integration coverage in `crates/runtime/tests/file_tool_acceptance.rs`: event ordering, persisted tool correlation, replay after reopen, and preservation of an external edit. Removed the duplicate inline scenario. The named bounded-process duplicates and temporary `f6_process_preflight.rs` are already absent from this tree, so they need no further action. This cleanup does not alter production behavior or move ownership boundaries.
