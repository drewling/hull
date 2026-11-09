---
title: File-first resume with one operational store
created_at: 2026-10-21
kind: adr
---

# ADR 0002: File-first resume with one operational store

Disposition: accepted 2026-10-21.

The alpha uses a fresh schema instead of migrations. On a schema mismatch, Store resets only a database it can identify as Hull's Store in its data directory; otherwise it returns an error. See [Store persistence](../../crates/store/src/persistence.rs) for the guard and current implementation.

## Context

The owner requires recovery after quit/crash/sleep and resume from files rather than chat history. Operational handoffs, attempts and wake intents must not split across competing sources of truth. The inspected OpenRig [`queue-repository.ts` at owner-fork `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3`](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-repository.ts#L790-L799) records closure and wake intent in one SQLite transaction. [SQLite's transaction contract](https://sqlite.org/atomiccommit.html) and [WAL constraints](https://sqlite.org/wal.html), retrieved 2026-10-21, establish mechanisms and limitations, not a blanket lossless guarantee.

## Accepted decision

Authored project/seat/spec files and compact checkpoints remain directly readable and revision-referenced. One local SQLite store is authoritative for operational state, accepted commands, attempt/effect receipts and the durable event cursor. Transcript history is evidence and provider context, not the obligation database.

Commit mutation, event, command deduplication and any required wake intent together, then acknowledge and publish. Use WAL, foreign keys on every connection and FULL synchronous durability for accepted mutations, with bounded readers/writer work. Keep the store off network filesystems.

Require linked SQLite 3.51.3 or later and verify it when opening Store. The primary WAL page, updated 2026-08-25, documents the WAL-reset bug and fixed/backported versions. The crate version alone is not sufficient evidence.

Filesystem and SQL cannot be assumed atomic together. Persist artifact-write intent, install staged content under a validated revision contract, then commit its reference. Reconcile interrupted writes by hashes without overwriting newer user-authored intent. Never rebuild operational history from Markdown claims.

Authored checkpoints cannot roll back queue/task lifecycle, effect status, acceptance receipts or later database transitions. Pin authored source paths and content revisions at run start and render intent and operational state as distinct projections.

## Approved v1 lifecycle limit

Lead decision, 2026-10-21: closing windows leaves a lightweight coordinator running. Dormant seat occupants shut down independently. Routines can wake them only while Hull is running and the machine is awake. Full Quit stops scheduling. On next launch/resume, reconcile due occurrences under explicit catch-up policy, running eligible work or surfacing it in the briefing. Install no helper or LaunchAgent in v1. Show running/stopped scheduling state explicitly.

**Known gap / REVISIT:** GOAL requirement 7 and away mode imply unattended wake, but v1 cannot dispatch after Quit or during machine sleep/off. This approved limitation is not a claim that the full unattended requirement is met. Revisit native background/wake support if awake-only operation is insufficient. Real macOS close, Quit, sleep and catch-up behavior remains a required slice 04/05 acceptance test.

## Alternatives and consequences

- Reject duplicate authoritative JSON/Markdown and SQL queues: conflict reconciliation would become the product.
- Reject chat-only recovery: it cannot reliably identify outstanding effects, owners or obligations.
- Pure-Rust redb remains a studied alternative, not a parallel store. Relational work/decision/event joins favor SQLite for this proposal, pending reviewed persistence findings.
- Tradeoffs: SQLite uses native code and checkpoint discipline, and depends on functioning filesystem/flush behavior. Crash safety must be tested on the target platform.

## Verification

Recovery and transaction, file and effect boundaries need kill/restart, disk-full and cursor replay coverage through public Runtime APIs. Cover fresh-schema initialization and the recognized-store reset guard. Slice acceptance and current test results are tracked in the relevant slice, not implied by this decision.
