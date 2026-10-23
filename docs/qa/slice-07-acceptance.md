# Slice 07 away-period acceptance specification

Plan item: 07-autonomy/A1

**Status:** executable acceptance contract draft, not implementation evidence. It is written to turn into Store/Runtime integration tests when the A1 public SQLite seam is merged. No build, runtime, provider, app, or SQLite behavior is claimed as observed here.

## Authority and boundary

This specification restates the Slice 07 SPEC and the A1 policy/interval/briefing contract candidate reviewed against core commit `b237988`. A1 owns durable presence, interval boundaries, decision/event linkage, and a bounded briefing projection. It does not add a permission engine, scheduler, decision queue, or second briefing database. Away presence is not authorization, does not expand project/tool access, and has no mandatory expiry. Only an explicit `Actor::User` changes presence in v1. Store assigns timestamps and event cursors.

The contract names `away_policy`, `set_presence`, `away_interval`, and `briefing_page` as the intended Store boundary. At the time this spec was drafted, `b237988` contained Core DTOs only; no A1 Store API or A1 PR was available. Treat names and behaviors below as acceptance targets, not a claim that those APIs are already present. Do not fabricate adapter seams or insert rows directly into SQLite to make a case pass. Seed records through existing public Store workflows; if a required seed workflow is not public yet, mark that case blocked until its real seam exists.

A1 is not the whole Slice 07 proof. The fenced-effect cases at the end are cross-layer A2 acceptance targets; the native interface remains A5. A1 Store passing alone cannot establish that away actions are safe or that the product is accepted.

## Shared real-SQLite fixture

Use a fresh on-disk SQLite database per test case, opened through the public Store API. Reopen the same database at each indicated boundary. Use distinct stable IDs for the test: user actor `U`, authorized projects `P1` and `P2`, unauthorized project `P3`, away interval `I1`, and unique command/event/work/decision/run IDs. All times and cursor values in assertions come from committed Store receipts/events, never from test wall-clock assumptions.

Seed, through public workflows, the following events where each case needs them:

- A completed work item whose `QueueItemClosed` event is `Completed` and has linked committed evidence.
- A decision answered at a particular answer revision, with its existing decision-history link.
- A failed run, an interrupted/uncertain run, an unresolved decision, and an active blocked obligation.
- Later events that resolve/close the waiting decision or unblock/close the obligation.
- Similar events in `P2`, and otherwise matching events in unauthorized `P3`.

If an existing public workflow cannot seed one of these records on the A1 candidate, record that exact dependency rather than hand-writing database rows. Evidence redacted or removed before projection must remain unavailable; the briefing must not recover old payload text as evidence.

## A1 acceptance cases

### A1-01: Initial state and explicit presence changes

**Inputs:** Open a new Store. Read the policy. Submit `SetPresenceInput { command_id: C1, actor: User, expected_revision: 1, mode: Away, interval: I1 }`.

**Expected:** Initial state is revision 1, `Present`, no active interval. The away transition atomically records revision 2, `Away`, active interval `I1`, one `AwayStarted` event, and one command receipt. `I1.started_at` is Store-assigned and `I1.start_cursor` equals exactly the cursor of that `AwayStarted` event. Reopen SQLite and observe the same policy, interval, event, and receipt.

Replay the identical `C1` payload after reopen. It returns the original receipt and does not add an event, increment the revision, or create another interval. Reuse `C1` with a changed payload conflicts. A new command with stale expected revision 1 conflicts without changing state or event history. Non-user actors cannot change presence.

### A1-02: Idempotent no-ops and interval identity

With `I1` active at revision 2, submit a new `Away` command at the current revision naming exactly `I1`. It is a no-op: no new revision, interval, or `AwayStarted` event. The same request naming a different interval conflicts with no mutation.

For `Present -> Present`, only `interval = None` is a no-op after command replay and revision checks. A closed interval ID is never reused. A new command attempting to enter/close against a closed or non-active ID conflicts. Exact replay of an earlier successful command still returns that command's original receipt before the closed-ID conflict rule is evaluated.

### A1-03: Return closes once, atomically, and survives restart

**Inputs:** With `I1` active, submit `SetPresenceInput { command_id: C2, actor: User, expected_revision: 2, mode: Present, interval: I1 }`.

**Expected:** In one commit, policy becomes revision 3 `Present` with no active interval, `I1.ended` is populated, and exactly one `Returned` event and receipt are recorded. `I1.end_cursor` equals exactly that event's cursor. Control events (`AwayStarted` and `Returned`) are boundary markers, not briefing items. Reopen SQLite and observe the closed interval and unchanged boundary values.

Exact replay of `C2` returns its original receipt without a second return or briefing. A different command attempting to close `I1` again conflicts without mutation. A stale expected revision conflicts. The close cursor cannot be inferred from a timestamp or wall-clock order.

### A1-04: Closed-interval projection maps durable events to truthful facts

Query a closed interval for `Actor::User`, authorized projects `[P1, P2]`, and a valid page size. The interval is `(start_cursor, end_cursor]`: exclude the `AwayStarted` and `Returned` control events themselves, exclude earlier events, include eligible events through the return boundary, and exclude anything after it.

For each seeded source event, assert exactly one projected item with the expected event ID, event cursor, project, and linkage:

| Durable source at the pinned high-water | Expected `BriefingKind` and links |
|---|---|
| `QueueItemClosed(Completed)` with committed work evidence | `WorkCompleted`; link task and the committed evidence. Do not treat `WorkAccepted` as completion. |
| W2b `DecisionAnswered` | `DecisionAnswered`; link the exact answered decision/revision through existing decision history, not a copied summary ledger. |
| `RunTransitioned(Failed)` | `Failure`; link the run. |
| Interrupted/uncertain run | `Uncertain`; retain the original Interrupted/Uncertain state and link the run. Never relabel it as failure or success. |
| Still-open `DecisionCreated`/`DecisionRouteAdvanced` or active `ObligationBlocked` | `Waiting` only while the event-derived state remains waiting at the page's high-water. Its item cursor is the last event that entered that still-waiting state. |

A later answer/terminal decision, unblock, or closure ends the corresponding `Waiting` projection at a high-water that includes that change. Do not use a mutable current row to rewrite the answer for an older pinned page. Deduplicate category projections by event ID. Do not infer a failure from cancellation, unknown text, or an unanswered question. Unknown cost is not zero. Redacted or missing evidence is visibly unavailable, never resurrected from an old payload.

Matching events in `P3` and references the caller is not authorized to see are absent from the page. Project attribution comes from validated event-envelope scope, not from a guessed payload field.

### A1-05: Cursor pins a bounded, stable page sequence

For an open interval, the first page's `high_water` equals the current committed event cursor. For a closed interval, it equals `end_cursor`. Items are in ascending committed-cursor order and constrained by the interval's exclusive-start/inclusive-end bounds.

Use a fixture with more qualifying items than one page. Request page 1 at limit 2 and retain its opaque `next` cursor and `high_water`. Commit another eligible event after page 1, then request page 2 with the returned cursor. Page 2 keeps the original high-water and does not include the new event. Replaying the same page cursor yields the same page contents and continuation. A fresh first-page request may observe the later event if it is within the queried interval and its new high-water.

The cursor is bound to interval, actor, canonical sorted unique authorized-project set, and query schema. Reusing it for another interval, another actor, or a different authorized-project set is rejected. A tampered/malformed cursor and a cursor claiming a high-water beyond the committed log are rejected. Reordering the same authorized project set must not silently change authorization semantics. Do not assume the cursor representation or alter its opaque encoding in tests.

Enforce limits without silent truncation: actor is `User`; project count is 1 through 128; page limit is 1 through 100; evidence references per item are at most 32. Zero or over-limit requests and over-limit nested output return explicit errors and do not return a misleading partial projection. Each page is a coherent read; never hold a SQLite transaction open between pages.

### A1-06: Presence/briefing reads do not mutate or authorize work

Read or paginate a briefing repeatedly, including after SQLite reopen. Verify that reading does not add events/receipts, answer a question, acknowledge acceptance, wake a seat, dispatch a tool, change presence, or delete source history. Notification metadata and a displayed briefing are not dispatch authority. A missing/redacted reference remains unavailable.

## Cross-layer A2 fenced-effect acceptance targets

These checks require the later public Runtime/broker seam and are not A1 Store-only results. Use real Runtime admission and registered local test sinks with invocation counters; do not call provider adapters directly. Before and immediately at effect dispatch, assert current presence/policy, request/proposal revision, project authority, user-model evidence, seat generation, cancellation, and human-control lease.

1. **Eligible bounded action:** With a user-approved decision for a supported bounded read, the exact current obligation is continued once through normal Runtime admission. Assert one allowed sink invocation, durable decision/continuation linkage, and a truthful result. A second invocation is not created by replay.
2. **Never-list and unknown actions:** For spend/money, client-facing send, irreversible action, credential/access change, and an unclassified tool, assert the decision remains held/approval-required and every external sink invocation counter remains zero. Unknown generic tools are not made safe by natural-language model claims.
3. **Stale authority races:** After decision/eligibility is computed but before dispatch, independently change presence to `Present`, policy revision, request/proposal revision or arguments, project authorization, occupant generation, cancellation, or human-input/delivery protection. Each stale grant is rejected at authoritative effect admission with zero sink invocation. No mode-off or handback path automatically flushes stale input or held delivery.
4. **Uncertain effect:** Simulate an effect whose external result is `Unknown`. The briefing reports `Uncertain`; automatic away retries do not reissue that effect to make the interval look complete. Only the product's explicit retry/recovery path may change it.
5. **Recorded answer versus delivered continuation:** Hold delivery behind human-control protection. The decision/answer may be recorded only according to the accepted contract, but the briefing must distinguish that from a delivered continuation; no away mode bypasses the lease or delivery hold.

For each negative case, compare both durable events/receipts and the actual sink counter. A model label, policy snapshot, or synthetic counter alone is not proof of effect fencing.

## Later A3/A5 integration checks

A3 must feed the same event-backed facts into the production Runtime projection: failures and uncertainty remain distinct, still-waiting items survive restart, duplicate return/replay does not duplicate facts, and summary-generation failure leaves the factual list usable. New events after a captured high-water appear only in a later page/query. Viewing or acknowledging never changes operational state.

A5 must exercise the actual release app's away/return controls, keyboard/focus and VoiceOver path, stale/error/empty/held states, authorized fact links, and redaction. UI appearance alone cannot substitute for A1/A2/A3 Store/Runtime evidence.

## Traceability and evidence record template

When these become runnable, record exact candidate commit, tree state, OS, Rust version, command, test names and outcomes. For each case above, attach the reopened SQLite observations and actual sink counts. Report failures as well as passes. Mark each A1, A2, A3, and A5 row separately; a green build or merged PR is not proof that the Slice07 SPEC proof contract passed.

**Current evidence status:** specification only. A1 candidate `b237988` adds Core types, but its public Store operations and integration tests were not available in the inspected branch; A1 PR is not open. No Cargo, Runtime, SQLite, sink, or native-app acceptance has been run for this specification.
