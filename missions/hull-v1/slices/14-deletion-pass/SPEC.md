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

## Round two: line budget (2026-11-10)

Tayo's call: the repo should be only a fast, memory-efficient harness plus agent orchestration plus the minimum UI to drive it. Round one took Rust from about 289k to 195k. Round two takes it to about 145k or lower. Measured on staging 2026-11-10, `git ls-files crates/<c> | xargs cat | wc -l`.

Seats decide how to hit the budget, not whether they may. A GOAL capability stays, but its implementation shrinks to the simplest thing that does it: no receipts, revisions, fences, leases or guards on it, plain functions, one table where one works. A feature GOAL does not name is deleted whole.

| Crate | Now | Budget | Cut | Owner |
|---|---:|---:|---:|---|
| app | 71.7k | 50k | 21k | ui-impl |
| runtime | 69.6k | 50k | 19k | core-impl |
| store | 35.1k | 25k | 10k | core-store-split |
| providers | 9.5k | 7k | 2.5k | core-impl-3 |
| core | 7.3k | 5k | 2.3k | core-impl-2 |
| mcp, voice | 2.0k | 1.5k | 0.5k | core-impl-2 |
| Total | 195k | 138k | 57k | |

Tests are about a quarter of every crate. Delete tests for removed code first, then mirror-the-code tests, keeping one test each for send, draft, persistence, secret redaction and restart.

Measure with net lines on `crates/` against staging (deletions minus insertions). A push that adds more than it deletes is reverted unless it fixes the build. Each owner reports the crate's line count after every push. Work lands on `s14-fat-refactor` (#2993), merged when CI is green.
