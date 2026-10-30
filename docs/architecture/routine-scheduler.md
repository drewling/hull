# W2c and W3c routine scheduler contract

2026-10-23. Plan items: 05-doing-the-work/W2c and 05-doing-the-work/W3c. Source design, not implementation acceptance. Uses the accepted Core `RoutineDefinition`, `Recurrence`, `OccurrenceKey` and `Occurrence` values. W0 DECISIONS remain authoritative. Do not create a parallel timer service, work queue or per-routine process.

## Clock and scheduler ownership

One Runtime-owned scheduler task serves all authorized projects on the existing Tokio driver. Introduce one injected clock shared by routine scheduling and wake retry/due calculations. Wall time determines civil deadlines. Monotonic time determines waiting and elapsed timeout, never persisted occurrence identity.

```rust
pub trait SchedulerClock: Send + Sync {
    fn now(&self) -> Timestamp;
    fn sleep_until<'a>(&'a self, wall_deadline: Timestamp)
        -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}
```

The production implementation converts each wall deadline into a monotonic Tokio delay and rechecks wall time after wake. Clock changes, system resume, routine edits and shutdown signal the same scheduler task to recompute its earliest deadline. Use a single bounded resynchronization wake at most once per minute to detect wall-clock shifts when the host gives no clock-change event. Disable that resynchronization timer while no routine is enabled. This is one shared polling timer, not per-routine polling. All queries and due batches are bounded. Test clock controls both now and wait readiness. Stop closes admission, cancels timer waiting and drains actual admitted work under existing Runtime shutdown rules.

## Civil resolution

Use the existing bundled Jiff database and Core's frozen tzdata revision, not machine-local timezone rules. At the source baseline this is IANA 2026e. `ValidatedZone` and serialized routine history retain their exact data revision. A dependency upgrade is not permission to silently reinterpret old occurrences. Unavailable historical rules are a visible resolution error until the routine is explicitly revised.

OneOff is already an absolute Timestamp. Daily and Weekly enumerate nominal local date/time keys in the saved named zone. Weekly canonical weekday order remains Core-owned. Resolve both fold instants and choose the earlier exactly once. A positively identified gap produces SkippedGap history and no work links. Unknown zone, Etc/Unknown, missing data, range errors or unclassified failures produce the typed visible resolution error, never a gap or UTC substitution. Never calculate tomorrow by adding 24 hours to a UTC instant.

The unique scheduled key is Core's nominal key including routine ID/revision, civil time, zone and data revision. Thus a gap has identity before a UTC instant exists. RunNow uses its CommandId key and requested_at, not a fabricated civil occurrence. Replaying RunNow returns the same receipt and occurrence.

## Store transaction boundary

core.impl owns W2c after W2b. Store persists definitions/revisions, next-due, occurrences, range history and links to the existing task/obligation/wake in one Immediate transaction. Runtime computes a candidate from a pinned routine revision. Store compares that revision, enabled/pause state and expected next-due, enforces unique occurrence key and one active occurrence, then commits occurrence plus normal work/wake links and advances next-due atomically. Two schedulers cannot produce duplicate tasks from the same nominal key. Injected SQL failure leaves none of those outputs partially committed.

Do not hold a SQLite transaction through Jiff enumeration, provider calls, file verification or timer waits. Read bounded candidate input, compute outside the transaction, CAS on commit. A race loses cleanly and recomputes current state. Edits create a new immutable routine revision affecting future calculation only. Stop future scheduling is separate from cancellation of active work. Delete retains old history and active uncertainty. Editing zone or tzdata must not rewrite prior scheduled instants/results.

Before W2c code, freeze concrete DTO names with Store owner using these existing values. Required operations are revisioned put/pause/delete, replay-safe run-now admission, bounded due-page, atomic occurrence/work production and bounded history. Do not invent a generic cron grammar or extra recurrence variants.

## Catch-up, overlap and pause

Coordinator execution is awake-only. On launch/resume recompute against persisted next-due and one captured now. For missed eligible nominal occurrences, admit only the latest within the accepted inclusive 24-hour lookback. Earlier missed keys are represented by a bounded coalesced range with exact count and endpoints, not silently discarded. Enumerate/count calendar days arithmetically or in bounded chunks, never an unbounded per-missed-day transaction. A batch that exceeds the explicit work budget yields a continuation cursor and schedules the next bounded turn rather than monopolizing the executor.

One active occurrence per routine. A due occurrence while the previous run remains active is recorded as Held with its nominal key and the reason previous run active, matching W0 gate 1 and the W4 history row. Keep at most one such held admission candidate per routine. Later missed keys retain exact coalesced range/count history, with the latest eligible key becoming the held candidate and the superseded key represented in that range rather than silently lost. On completion, the held candidate is considered under the accepted latest-one/inclusive-24-hour rule with fresh admission checks, not replayed as a burst. An aged-out candidate remains explained in history and is not dispatched. Active-run holding is distinct from HumanControl holding, which always requires explicit selected release.

Paused ranges are skipped and recorded, including an open paused interval. Resume does not convert paused ticks into catch-up work. Human-control protection is different: a due occurrence may be Held with its existing work/wake links and typed HumanControl reason. Restart or handback never flushes held delivery. Explicit fresh selected release validates current generation/control/authority through the existing guard. Scheduler cannot bypass this by issuing a new nominal key.

## Lifecycle and results

Store occurrence state follows actual admission/delivery/run events, never elapsed time or model prose. Record delivered_at, started_at and finished_at only when observed. Pre-dispatch failure can have a finish without a start. Preserve EffectUncertain and Interrupted semantics, never retry merely to fill a result. Results remain immutable ArtifactRefs linked to the real task/run and the existing decision inbox or return briefing, not a routine-only result database.

## Missed windows and explicit retry: implementation follow-through

Current main at `961f7117` already contains catch-up code and a last-terminal-run Store projection, even though the candidate commits `fe0b6c18` and `cef3ec1b` are not ancestors. Compare behavior, not commit ancestry, before porting anything. The accepted policy above remains latest eligible occurrence only within the inclusive 24-hour lookback, not run-all; older, paused, DST-gap and superseded windows remain recorded. Bound enumeration to 128 candidate nominal keys per scheduler turn; a durable continuation carries the highest eligible key seen so far across chunks and cannot dispatch an intermediate candidate before finding the latest. Journal/occurrence records retain revision-pinned nominal keys, exact skipped or coalesced range endpoints and counts, reasons, and real links only for actual admitted work. Coalesced history rows and any admitted occurrence commit in the same Store transaction as the corresponding next-due and continuation update. Deduplicate replay using revision-pinned nominal occurrence keys and stable range identity, not newly generated history command IDs alone. Reopen and races must neither duplicate work nor silently lose windows. A clock or resolution error is visible, not an invented gap.

Routines shows the actual next-run projection, the latest observed terminal success, failure or cancellation with its real timestamp, and accessible missed-window history with counts, ranges and reasons. Cancellation is distinct, not labeled failure; main's current projection maps Cancelled to Failed and needs changing for this presentation. Unknown, pending, held, interrupted and effect-uncertain are not successful or failed last runs. Show an interrupted or uncertain latest occurrence separately without replacing an older genuine terminal result. A paused routine does not promise an active next run. Display values derive from persisted occurrence facts, not a fabricated counter. Existing list presentation and fixture coverage are not proof of real catch-up or native acceptance.

`RuntimeCommand::RetryInterrupted` exists on main but has no production App or CLI caller. The explicit user action targets the selected interrupted run, never a scheduler tick, restart, handback or automatic retry. Re-read authorized current state and reconstruct the original immutable run context, route and execution input from its validated persisted work execution input; do not trust client-supplied owner or synthesize messages. The current command accepts caller messages and output limit; replace those retry inputs with a Store-backed lookup and validation of the immutable execution input and its artifact before dispatch, rather than accepting caller substitutions. A new deliberate retry receives a fresh command and attempt identity, persisted together before dispatch; an ambiguous submission retries the same command, attempt and payload, returning its receipt rather than creating another attempt. A changed payload under that identity conflicts. Store and Runtime must recheck project, ownership/generation, control, eligibility and unresolved-effect fences at admission; refuse while under HumanControl or an effect is unresolved, explain the recoverable state and do not dispatch or imply effects did not happen. Preserve the draft and prior history. Retry is not a release of HumanControl-held work.

Required production-path tests: 24-hour boundary and just outside; downtime longer than one 128-key chunk, with only the globally latest eligible key dispatched; DST fold/gap, paused range and active-run overlap; exact coalesced history and concurrent admission; injected Store failure between history append and next-due write rolls back both; crash/reopen replay deduplicates nominal and range identities. UI tests cover next/last/missed, cancellation distinct from failure, unknown and held states, and an effect-uncertain latest occurrence shown separately without replacing an older terminal result. For retry, cover the first explicit App or CLI action at its real public boundary, immutable input reconstruction and mismatched input, duplicate or lost-response replay, changed-payload conflict, stale occupant generation, foreign-project rejection, HumanControl refusal, unresolved-effect refusal, restart and no automatic dispatch. Do not treat the command enum or a synthetic reducer as user-visible proof.

## Acceptance mapping

| Requirement | Real public path |
|---|---|
| DST | Named New York fold/gap plus a second DST zone and a non-hour transition zone. Earlier fold once, gap history with zero work, invalid zone/data visible. |
| Shared clock | Deterministic clock advance/backward shift, resume and edit signal drive the real scheduler facade. One shared wait, no busy loop. |
| Atomic production | Competing real SQLite connections, rollback injection, reopen, same-key/RunNow replay and altered-payload conflict prove one occurrence/task/wake. |
| Catch-up | Exactly 24h boundary and just outside, including a DST-change day, long downtime, active-run Held history and overlap completion, and paused interval: latest admitted once, exact coalesced/skipped ranges. |
| Guard | Takeover races due admission, held restart/handback remains held, explicit selected release only. |
| History | Revision/zone/data edit and deletion preserve prior instants, result refs and uncertain effects. Real subprocess relaunch restores next-due without duplicate work. |

No scheduler, timer, Store API or acceptance test has run under this documentation. W2c concrete signatures are a Store-owner freeze before implementation. W3c consumes that merged transaction seam and existing W3a/W3b/F5 dispatch, never a direct adapter path.
