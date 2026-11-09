---
id: OPR.99.0.17.14
slice: 14-deletion-pass
mission: hull-v1
status: active
stage: wip
created: 2026-11-03
intent: "Delete 50k+ of ~289k lines of alpha over-building with no change to GOAL capabilities."
---

# Slice 14: Deletion pass

Tayo's direction (2026-11-03): 50 to 100k lines can go without changing function. Deletion beats new work. No PR size cap (#1209). Merge bar is green checks and no leaked secret.

## Keep

GOAL and GOAL-V2 capabilities. Preserve send, draft, persistence and data-loss safety, and secret redaction with only the tests needed to protect them. Hull runs long-lived agent teams. Keep a swarm running: restart, handoff and many seats must just work. Anything that gets in the way of that is cut.

Tayo's 6 Nov send-path goal remains: keep caller-created work and seat messages on the existing Runtime/Store Generate admission seams without adding a public API or persistence machinery. App seat chat uses `Runtime::deliver_seat_message`; work generation uses the existing Generate path. Store admission persists an admitted initial user turn directly as a transcript message; the obsolete test-only transcript-file reader and its error variants are removed. Messages sent while a seat is running wait in Runtime memory and are delivered on the next turn while the process remains running. This in-memory queue is accepted alpha behavior, not a deletion target or a promise of restart durability. Preserve seat-control actor, holder, request, and revision authorization, the durable paused-admission guard, Store and local quiescence checks, send, draft, restart, and secret safety. The opaque process-local seat-control capability and its persisted digest are not required.

## Delete bias

State machines, fences, leases, lineage, hash and receipt machinery on non-send paths, error taxonomies, duplicated logic, capture and fixture code in production files, wrappers and one-impl traits, never-called `pub` items, and tests that mirror the code they test. Do not move code aside. Git history is the backup.

## Measured baseline (`wc -l` on staging `f57d9d66`, 2026-11-03)

Rust total about 289k: runtime 106.5k, app 84.5k, store 70.8k, providers 13.3k, core 8.2k, voice 2.0k, mcp 1.7k.
Tests are about 123k of that: `crates/*/tests` 37.6k, `runtime/src/tests` 15.1k, inline `#[cfg(test)]` modules 69.8k (approx).
Examples are 4.0k. Mentions: receipt 2051, fence 2630, lease 1319, payload_hash 488.

Done when no over-machinery traces remain: guards for unhit failures, tests of removed behavior, docs asking for either.
