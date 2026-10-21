# Persistence and idle shutdown

Checked 2026-10-21 UTC for GOAL.md requirements 11 and 1. The intended guarantee is recoverable project/seat state after app quit, crash or restart, and idle shutdown with preserved state. No power-loss test was run here. Process exit and laptop sleep are distinct; no local scheduler executes while the machine is powered off, and this research does not establish macOS background-service behavior.

## Current OSS examples

| Example | Verified evidence, date and licence | Take / leave |
|---|---|---|
| [SQLite WAL](https://sqlite.org/wal.html) | Primary storage docs, page says last updated 2026-08-25; SQLite public domain. [Rusqlite](https://github.com/rusqlite/rusqlite/tree/661107f6eb5d7477c61be1221744de3ad96c53e7), commit 2026-10-18; its pinned [Cargo.toml](https://github.com/rusqlite/rusqlite/blob/661107f6eb5d7477c61be1221744de3ad96c53e7/Cargo.toml#L12) declares MIT. | SQLite transactions suit single-machine canonical state. WAL permits readers while a writer appends, but only one writer at a time, needs same-host shared memory and periodic checkpointing. Keep DB off network filesystem. `rusqlite` `bundled` uses its bundled SQLite; verify actual version. |
| [Goose session manager](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/session/session_manager.rs) | Commit 2026-10-21, Apache-2.0. | SQLite-backed sessions, migrations, session type, provider/model, usage/cost and schedule relationship. Its high-level session persistence is a schema/domain reference, not crash-safety proof by itself. |
| [jcode upstream](https://github.com/1jehuang/jcode) and [Tayo's fork](https://github.com/tayoonabule/jcode) | Local fork checkout commit `bbdca493d97f6473b71a248764d13bc9c9b803fb`, MIT, inspected 2026-10-21; this commit was not found in the fork's GitHub remote on that date, so the SHA is local-only. `crates/jcode-base/src/session/persistence.rs:26-62,77-99,182-217`; sibling `session/journal.rs` and `storage_paths.rs`. | Snapshot-plus-journal, drain in-flight saves before exit and deduplicate journal replay after a checkpoint interruption. Port its invariants/tests where needed, not path format or JSON messages as Hull's domain model. |
| [redb](https://github.com/cberner/redb/tree/6b2d24eb9a027a16a46fc8384a24c43e087feb5a) | At commit 2026-10-17, the pinned [Cargo.toml](https://github.com/cberner/redb/blob/6b2d24eb9a027a16a46fc8384a24c43e087feb5a/Cargo.toml#L7-L9) inherits `MIT OR Apache-2.0` from workspace metadata at [lines 18-21](https://github.com/cberner/redb/blob/6b2d24eb9a027a16a46fc8384a24c43e087feb5a/Cargo.toml#L18-L21), and the [README](https://github.com/cberner/redb/blob/6b2d24eb9a027a16a46fc8384a24c43e087feb5a/README.md#L89-L96) says either license may be chosen; both [LICENSE-MIT](https://github.com/cberner/redb/blob/6b2d24eb9a027a16a46fc8384a24c43e087feb5a/LICENSE-MIT) and [LICENSE-APACHE](https://github.com/cberner/redb/blob/6b2d24eb9a027a16a46fc8384a24c43e087feb5a/LICENSE-APACHE) are present. GitHub's repository classifier reports Apache-2.0. | Embedded ACID pure-Rust KV, copy-on-write B-trees, crash-safety claim. Evaluate only if Hull needs KV semantics; it doesn't replace SQL relational queries, migrations or event/report joins. README microbenchmarks are author-reported, not Hull performance evidence. |

## Important SQLite recency finding

SQLite's primary [WAL page](https://sqlite.org/wal.html) reports a WAL-reset corruption bug found 2026-03-03, updated 2026-08-25: likely SQLite 3.7.0 through 3.51.2; fixed in 3.51.3 and backports 3.50.7/3.44.6. It concerns concurrent same-file writers/checkpoint operations in WAL mode. Do not infer an arbitrary OS SQLite or old bundled version is safe. Pin/verify a fixed SQLite release, keep WAL workloads single-host, and regression-test concurrency. This finding is more important than a generic "SQLite is crash safe" claim.

## Recommendation

**Inference from SQLite's transaction/WAL contract and the two application implementations:** use one local SQLite database as Hull's source of truth, with schema migrations and explicit transaction boundaries. Select Rust interface and bundled version in slice 02 after inspecting feature/MSRV and WAL-reset fixed-version status. Keep externally-authored project files separate from authoritative runtime state, and don't make chat history the only recovery format.

Persist identity, project ownership, queue/work state, seat/task intent, provider/model/usage attempts, routine run occurrence, authorization decisions and external-effect IDs. Append significant lifecycle events transactionally with the corresponding state transition. For file edits or subprocess output that cannot share a DB transaction, persist an intent/effect record first, make the operation idempotent or reconcilable, then record the result. On startup, recover stale `running` rows through leases and explicit reconciliation; never assume an interrupted external tool did nothing. A retry of generation is not a retry license for a completed tool side effect.

If using SQLite WAL, enable foreign keys, choose durability (`synchronous`) deliberately, ensure checkpointer progress, and open bounded transactions. App shutdown: stop new work, cancel/await workers within a deadline, flush and persist state, checkpoint as chosen, then exit. Do not `process::exit` around running saves. jcode's `drain_saves_for_shutdown` and journal replay dedupe are examples of guarding an interruption window.

Idle policy should distinguish UI hidden/window closed, app inactivity, seat inactivity, pending work, provider waits and active tool calls. An independent activity oracle must not call unknown state idle. Shut down only a truly quiescent child after a configurable grace period; persist a resume record (project, seat, selected model, task/effect IDs and conversation checkpoint references) first. Wake through durable queued work, not replayed keystrokes. Keep the UI and durable coordinator alive until every seat is stopped or recoverably checkpointed. User takeover suppresses idle-kill and automatic control. Auto-restart needs bounded backoff and visible unhealthy state.

## UI evidence

No Mobbin result located a machine-idle shutdown or crash-recovery screen. **UNVERIFIED, not evidence of absence.** Mobbin connector and schedule examples cited in their respective reports do not substantiate lifecycle UI. Research this screen when slice 04 designs seats. Show last checkpoint, active work, shutdown countdown, keep-awake/takeover and a clear resume status. Don't imply asleep or powered-off machines can run jobs.

## Proof targets and unresolved decisions

- Kill process at each write boundary: job claim, event+state transaction, journal checkpoint, tool intent before/after effect. Relaunch and assert no lost or duplicated lifecycle/effect.
- Test migration rollback, corrupted final journal line, active lease expiry, graceful-shutdown timeout and disk-full behavior.
- Use a fixed, verified SQLite at or after 3.51.3 if WAL enabled. Exercise multiple same-file connections through writes/checkpoints.
- Decide daemon/helper vs app process, window close vs Quit, and macOS launch/resume contract in architecture. No crate, app lifecycle, sleep wake or performance benchmark was selected here.
