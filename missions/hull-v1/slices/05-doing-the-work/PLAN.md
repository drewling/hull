# Slice 05 implementation plan

<!-- mission-status:start -->
## Generated plan delivery status

Done means all listed delivery PRs merged. It is not proof-contract acceptance. Unmapped items remain open.

| Plan item | State | Delivery PRs |
|---|---|---|
| W0 | done | #168, #175, #177, #180, #199, #218, #230, #253 |
| W1 | done | #222 |
| W2a | done | #240, #244 |
| W2b | done | #262 |
| W2c | done | #309 |
| W3a | done | #242, #247, #248 |
| W3b | done | #313, #318 |
| W3c | done | #309 |
| W4 | done | #311, #314 |
| W5a | open | none recorded |
| W5b | open | none recorded |
| W5c | open | none recorded |
| W6a | done | #304 |
| W6b | open | none recorded |
<!-- mission-status:end -->

Design owner: design.architect. Routing and merge owner: main.lead. Date: 2026-10-21. Documentation only, not permission to start product code. [SPEC](SPEC.md) and [GOAL](../../../../GOAL.md) are acceptance authority. Exact public Rust additions are frozen by their owners before dependent PRs, not invented by this plan.

## Scope, current evidence and entry gate

Ship three connected workflows in the existing native workbench: project-scoped ad-hoc or mission/slice work, one cross-project decision inbox, and recurring/one-off work producers. Every path uses the same task, obligation, owner-generation, wake, run and effect machinery. Do not build another queue, agent loop, daemon, notification service or crate.

Planning and review may proceed now. Implementation starts once W2a is merged and the F5 and control API is stable (narrowed 2026-10-23, see DECISIONS.md). Real F5 and guard behaviour acceptance is required before W3a merges, and native slice 04 acceptance is required for integrated slice 05 acceptance. Merged core/store/MCP contracts alone do not close that gate. At plan drafting, the preceding PROGRESS files still contain scaffold placeholders; no complete phase acceptance is inferred from them. QA checked the real entry path on 2026-10-21: `cargo run -p hull-app` prints only Hull 0.1.0, `crates/runtime/src/lib.rs` is empty, and the runtime test target exercises support contracts rather than workflow APIs. Therefore the workflow/native acceptance path is currently blocked by the entry gate, not proven by scaffold tests. F2b recovery methods and the F5 loop must be checked against their actual merged implementation before this slice depends on them. See [foundation acceptance](../../../../docs/qa/foundation-acceptance.md), [slice 03 plan](../03-foundation/PLAN.md), [slice 04 plan](../04-ui-and-seat-view/PLAN.md), [foundation interfaces](../../../../docs/architecture/foundation-interfaces.md) and [durability contract](../../../../docs/architecture/durability-and-events.md).

In scope: project and optional mission/slice management needed to create and finish real work; correct seat assignment/handoff; blocked-work escalation and typed manual answer/continuation; routine editing, durable due occurrences, wake and result history; transport-neutral notification events. Out of scope: learned suggestions/user model (06), confidence-based autonomous answering, away switch and composed return briefing (07), voice (08), remote access/mobile delivery, background helpers, generic workflow builders and new connector breadth. Retain durable result/event references for the later briefing without fabricating a briefing screen now.

**Approved lifecycle limitation:** per [ADR0002](../../../../docs/adr/0002-file-first-durability.md), scheduling runs only while Hull's coordinator is running and macOS is awake. Window close is not Quit. Full Quit/sleep/off means no on-time execution; show that limit in the editor and scheduling status, then reconcile due work on resume/next launch. Install no LaunchAgent. Preserve the GOAL 7 unattended-wake **REVISIT**, not a claim that the full wake requirement is satisfied.

## Evidence and design direction

Use the merged research on [work structure](../../../../docs/research/missions-adhoc-work.md), [inbox](../../../../docs/research/decision-inbox.md) and [scheduling](../../../../docs/research/routines-scheduling.md). These are inspected examples and proposals, not implementation evidence. Source dates below are inspection dates, not claims of latest releases.

| Primary/reference source, checked 2026-10-21 | Applicable lesson and boundary |
|---|---|
| [OpenRig queue repository, owner baseline e69be7b](https://github.com/tayoonabule/openjig/blob/e69be7b8bd72daefda1cc638d7d0c30fba8b07d3/packages/daemon/src/domain/queue-repository.ts) and [Plane issue model, 6c16585](https://github.com/makeplane/plane/blob/6c16585c81bac84d8ce67110c70a69b1bf07f10b/apps/api/plane/db/models/issue.py) | Existing research inspects typed handoff/history and task-first optional grouping. Preserve intent versus operational state. Plane is AGPL, behavior study only. Do not copy its source. |
| [LangChain typed human review, e6d83ef](https://github.com/langchain-ai/langchain/blob/e6d83ef6a6e2482cd55691023c51e45d7584a94f/libs/langchain_v1/langchain/agents/middleware/human_in_the_loop.py) and [OpenHands confirmation mutation, 9057a57](https://github.com/OpenHands/OpenHands/blob/9057a57f4a7b5a74e93989090edaffc21e3554ff/src/hooks/mutation/use-respond-to-confirmation.ts) | Inspected in inbox research: bind response kind to request and suppress duplicate submissions. Client disabling alone is not durable deduplication. A conversational answer is not tool authorization. |
| [Goose scheduler, 7143ddd](https://github.com/aaif-goose/goose/blob/7143dddf732be1b259f2fde83f225b44d10caf71/crates/goose/src/scheduler/full.rs) and [Apalis, b3055bd](https://github.com/apalis-dev/apalis/tree/b3055bd4f30cd82ac17fa7eedd0d31e5fdcd99d5) | Goose source reread for this plan: job pause, session execution, persistence and cancellation. Its JSON `persist_jobs` is not Hull's transaction/recovery protocol. Apalis research informs durable workers, not adoption of a distributed framework. Keep Hull's SQLite as authority. |
| [Chrono local-time mapping](https://docs.rs/chrono/latest/chrono/offset/enum.LocalResult.html) | Reread for this plan: local time can be unique, ambiguous, nonexistent or fail resolution. Do not silently unwrap or treat resolution failure as a skipped run. This is API evidence, not selection of a new parser/version. W0 verifies exact resolved parser/timezone versions before use. |
| [Todoist date/time picker, Mobbin](https://mobbin.com/screens/6c83da1c-f6be-4326-b0d7-2ddcfa14ae5b) | New query and high-resolution inspection: task list context stays visible beside date shortcuts, calendar, selected time and Repeat action. Useful progressive disclosure, but no visible timezone, DST or catch-up contract is proved. Hull must add those. |
| [Asana follow-up task, Mobbin](https://mobbin.com/screens/db36d60c-32d6-44b8-8aa7-a68f1112bbb2) | New query and high-resolution inspection: explicit assignee/project chips, original task context and Create task in a compact modal. Useful for capture/routing context, not evidence of project-only validation or keyboard behavior. |
| [Lemni inbox](https://mobbin.com/screens/a51199fe-5119-4d13-aac6-c93247c6071e), [Asana approval](https://mobbin.com/screens/e94342b0-adf8-4b9e-85ce-c01c0909cf9a), [Snowflake scheduling](https://mobbin.com/screens/e6095f0b-0414-4032-a454-9cd3b351edb9) | Previously inspected high-resolution screens in the merged research: list/detail actor attribution, explicit response alternatives and timezone/ownership summary. Reinspect in W4's board before styling. Static screens do not prove reliable delivery or execution. |

The designer uses /impeccable and /design-taste-frontend to extend the accepted slice 04 surface brief/token authority, not start a second theme. [PRODUCT.md](../../../../PRODUCT.md) records only confirmed product intent and defers visual authority to the accepted U2a brief; GOAL.md stays the source of truth. The dated designer TODO in PRODUCT.md remains an explicit W5/W6 gate until the brief is accepted. W4 resolves and extends that brief, not an invented visual authority. After slice 04 ships, designer-owned root DESIGN.md documents the shipped system. This is a scoped workflow plan, not a visual design deliverable. Do not redistribute Mobbin imagery or copy AGPL application source. Retain required legal notices once for copied code, following docs/CONVENTIONS.md. No per-item PROVENANCE step is required.

The author visually inspected the downloaded high-resolution Todoist/Asana images; the independent PR41 reviewer verified their pages/titles but could not independently verify image contents. W4 reinspection remains required before using these references as visual acceptance authority. Static references do not prove Hull behavior.

## Required behavior contracts

These are requirements for W0's owner-acknowledged interface additions. They do not assert that the named types or files already exist.

### W0 and W1 contract authority

`DECISIONS.md` is the authority for accepted W0 policy. The W1 Core value shapes below were ACKed by the design architect and owner on 2026-10-22. They freeze values only. They do not claim compilation, Store or Runtime implementation, Store/Runtime acceptance, scheduler behavior, or closure of the slice 03/04 entry gate. If a value description conflicts with an accepted W0 decision, the decision record wins. All mutations continue to use the existing `CommandId`, receipt, and authority protocol rather than a second command bus.

### W1 frozen Core value contract

Existing `Scope`, `Actor`, and shared IDs remain the foundation. Add opaque UUID-v7 `DecisionId`, `DecisionOptionId`, `RoutineId`, and `OccurrenceId`, plus positive `DecisionRevision` and `RoutineRevision` values. Revisions reject zero and use checked increment. These values are not authorization tokens.

```rust
struct DecisionRequest {
    id: DecisionId,
    revision: DecisionRevision,
    scope: Scope,
    created_at: Timestamp,
    origin: DecisionOrigin,
    route: Vec<DecisionRouteHop>,
    current_hop: Option<u32>,
    state: DecisionState,
    urgency: DecisionUrgency,
    blocked: BlockedWorkContext,
    question_kind: DecisionQuestionKind,
    question: String,
    response_options: Vec<DecisionOption>,
    evidence: Vec<ArtifactRef>,
    proposal: Option<PinnedProposal>,
}

struct DecisionOrigin {
    task: Option<TaskId>, obligation: Option<QueueItemId>,
    requester: SeatId, requester_generation: Generation,
}
struct DecisionRouteHop { holder: Actor, entered_at: Timestamp, state: DecisionHopState }
enum DecisionHopState { Waiting, Current, Answered, Superseded }
enum DecisionState { Open, Answered, Cancelled }
enum DecisionUrgency { Normal, Urgent }
enum DecisionQuestionKind { Choose, ApproveAction, ResolveBlock }

struct BlockedWorkContext { count: u32, items: Vec<BlockedWorkItem>, summary: String }
struct BlockedWorkItem { task: Option<TaskId>, obligation: Option<QueueItemId>, scope: Scope, summary: String }
struct DecisionOption {
    id: DecisionOptionId,
    response: DecisionResponseKind,
    label: String,
    constraints: Vec<DecisionConstraint>,
    action: Option<PinnedAction>,
}
enum DecisionResponseKind { Choose, Approve, Reject, Defer, ResolveBlock }
enum DecisionConstraint {
    AllowedValues(Vec<DecisionValue>), NonEmptyText, MaximumTextBytes(u32),
    MustPreserveScope(Scope), RequiresGeneration(Generation), RequiresExplicitConfirmation,
}
enum DecisionValue { Text(String), Count(u32), Scope(Scope) }
struct PinnedAction { artifact: ArtifactRef, source_revision: SourceRevision }
struct PinnedProposal { artifact: ArtifactRef, source_revision: SourceRevision }
struct DecisionAnswer {
    decision: DecisionId,
    expected_revision: DecisionRevision,
    command: CommandId,
    actor: Actor,
    origin: AnswerOrigin,
    selected_option: DecisionOptionId,
    payload: DecisionResponsePayload,
    proposal: Option<PinnedProposal>,
    note: Option<String>,
}
enum AnswerOrigin { Manual, Automatic { delegating_authority: Actor } }
enum DecisionResponsePayload {
    Choose { value: DecisionValue }, Approve, Reject { reason: Option<String> },
    Defer { until: Option<Timestamp> }, ResolveBlock { answer: String },
}
```

Decision values require non-empty question, route, and response options. Option IDs are unique, labels are non-empty, question kind and response kind agree, and approval options carry an immutable action pin. An answer selects an option from the current revision and carries a payload of the matching kind that satisfies its typed constraints. `ResolveBlock` records an actual answer payload. `note` is explanatory only. Text does not authorize tools or alter action arguments. A manual answer may omit the request's optional proposal. If supplied, a proposal pin must match the current request. An automatic answer records `Actor::System` and a separate delegating authority. Runtime and Store validate current membership, holder, generation, delegation, and command replay at mutation time.

```rust
struct RoutineDefinition {
    id: RoutineId,
    revision: RoutineRevision,
    scope: Scope,
    target: SeatId,
    work: PinnedRoutineWork,
    recurrence: Recurrence,
    enabled: bool,
    missed_policy: MissedRunPolicy,
    paused_ranges: Vec<PausedRange>,
    next_due: Option<NextDue>,
}
struct PinnedRoutineWork {
    outcome: String, done_condition: String,
    payload: ArtifactRef, source_revision: SourceRevision,
}
enum Recurrence {
    OneOff { at: Timestamp },
    Daily { at_local: jiff::civil::Time, zone: ValidatedZone },
    Weekly { weekdays: Vec<jiff::civil::Weekday>, at_local: jiff::civil::Time, zone: ValidatedZone },
}
struct ValidatedZone { /* private canonical IANA name and timezone-data revision */ }
enum MissedRunPolicy { CoalesceLatestWithin24Hours }
struct PausedRange {
    paused_at: Timestamp, resumed_at: Option<Timestamp>,
    first: Option<NominalScheduledOccurrenceKey>,
    last: Option<NominalScheduledOccurrenceKey>, skipped_count: u64,
}
struct NextDue { nominal: NominalScheduledOccurrenceKey, resolved_at: Option<Timestamp> }
```

The recurrence grammar is exactly one-off, daily, and weekly. One-off values are absolute instants with no zone. Recurring values use a validated named zone and civil time. Weekly weekdays are non-empty, unique, and in canonical order. `ValidatedZone` is opaque and resolves and deserializes only through the bundled Jiff timezone database. Pin `jiff = "=0.2.38"` with `default-features = false` and features `std`, `serde`, and `tzdb-bundle-always`, plus `jiff-tzdb = "=0.1.9"` with default features disabled. The bundled IANA revision is `2026e`. Reject `Etc/Unknown`, invalid or unavailable zone data, invalid civil values, out-of-range conversion, and unresolved mappings as visible typed errors. A positively identified gap is skipped. A fold resolves once to the earlier instant. Do not fall back to host timezone data or silently shift a gap. Preview and execution use the same pinned resolver. Paused intervals can be open-ended. Due occurrences in a paused interval are recorded as skipped and are not held for later replay. Missed eligible work coalesces into at most one catch-up within 24 hours with its skipped range and count recorded. `next_due` is a projection of the definition and occurrence history, not source of truth. The work payload and source revision are independent immutable pins.

```rust
enum OccurrenceKey { Scheduled(NominalScheduledOccurrenceKey), RunNow { command: CommandId } }
enum NominalScheduledOccurrenceKey {
    OneOff { routine: RoutineId, revision: RoutineRevision, at: Timestamp },
    Recurring {
        routine: RoutineId, revision: RoutineRevision,
        local: jiff::civil::DateTime, zone_name: String, tzdata_revision: String,
    },
}
struct Occurrence {
    id: OccurrenceId, key: OccurrenceKey, routine: RoutineId,
    routine_revision: RoutineRevision, timing: OccurrenceTiming,
    disposition: OccurrenceDisposition,
    task: Option<TaskId>, obligation: Option<QueueItemId>,
    wake: Option<WakeId>, run: Option<RunId>, created_at: Timestamp,
    delivered_at: Option<Timestamp>, started_at: Option<Timestamp>,
    finished_at: Option<Timestamp>, result: Option<ArtifactRef>,
}
enum OccurrenceTiming { Scheduled { resolution: OccurrenceResolution }, RunNow { requested_at: Timestamp } }
enum OccurrenceResolution {
    Resolved { scheduled_for: Timestamp, offset_seconds: i32 },
    SkippedGap { local: jiff::civil::DateTime, zone_name: String, tzdata_revision: String },
    Error { reason: OccurrenceResolutionError },
}
enum OccurrenceDisposition {
    Pending, Held { reason: HoldReason }, Skipped { reason: SkipReason },
    Coalesced { into: OccurrenceId, covered: NominalRange, count: u64 },
    Enqueued, Delivered, Running, Completed, Failed { reason: OccurrenceFailureReason },
}
enum HoldReason { HumanControl, ActiveOccurrence, ResolutionError }
enum SkipReason { DstGap, RoutinePaused, ExplicitSkip, SupersededByCatchUp }
enum OccurrenceFailureReason {
    TargetUnavailable, AuthorizationDenied, CredentialUnavailable,
    AdmissionRejected, EffectUncertain, ExecutionFailed,
}
struct NominalRange { first: NominalScheduledOccurrenceKey, last: NominalScheduledOccurrenceKey }

enum DecisionError {
    EmptyQuestion, EmptyRoute, InvalidCurrentHop, MissingBlockedContext,
    NoResponseOptions, DuplicateOptionId, EmptyOptionLabel,
    QuestionResponseMismatch, MissingActionPin, ResponseKindMismatch,
    ResponseConstraintViolation, StaleRevision, NotCurrentHolder,
    ActorNotAuthorized, OptionNotAllowed, ProposalRevisionMismatch,
    AlreadyAnswered, ScopeMismatch,
}
enum RoutineError {
    EmptyOutcome, EmptyDoneCondition, MissingWorkPayload, InvalidScope,
    TargetNotAuthorized, EmptyWeekdays, DuplicateWeekday, NonCanonicalWeekdays,
    InvalidCivilTime, InvalidZone, UnknownZone, ForbiddenUnknownZone, MissingTzdata,
    InvalidTzdataRevision, AmbiguousOneOff, UnclassifiedLocalTime,
    InvalidTimestampRange, InvalidPausedRange, InvalidNextDue, RevisionConflict,
}
enum OccurrenceResolutionError {
    InvalidZone, UnknownZone, ForbiddenUnknownZone, InvalidCivilTime,
    UnclassifiedLocalTime, MissingTzdata, InvalidTzdataRevision, TimestampOutOfRange,
}
enum OccurrenceError {
    IdempotencyPayloadConflict, ScheduledKeyPayloadConflict, MissingRoutineRevision,
    StaleRoutineRevision, InvalidTransition, InvalidRange, EmptyRange, CountOverflow,
    ScopeMismatch, TargetNotAuthorized, ActiveOccurrenceExists, ResolutionBlocked,
}
struct InvalidWorkflowRevision;
```

A recurring nominal key includes local civil time, routine revision, zone, and timezone-data revision, so it also represents a DST gap without inventing an instant. Run-now uses its caller's `CommandId` as its key and keeps `requested_at` separate from any scheduled time. Resolution is separate from execution disposition. A resolution error is held without work links. A positively identified gap is skipped without work links. Optional task, obligation, wake, and run links appear only when those records exist. A human-control hold may preserve links to real existing work. Failed occurrences carry a typed reason and finish time. Delivery and start timestamps appear only when observed. `EffectUncertain` is a classification only. It does not settle an effect or authorize a retry. Paused skips and coalescence retain nominal ranges and counts. Runtime dispatch remains on F5's existing claim and idempotent `begin_run` path.

This subsection records source-approved values only. Compilation, Core integration, Store schema/transactions, Runtime APIs, and public Runtime/SQLite acceptance remain pending. These values grant no lease, authorization, delivery, or command admission.

**W1 merge gate:** accepted W0 policy remains in `DECISIONS.md`. If required policy or an implementation boundary is unresolved, keep the dependent work blocked rather than select incompatible semantics.

### Work and optional scope

- Project is mandatory. Mission is optional; slice requires a matching mission/project. Support project creation/root selection and mission/slice creation or authored import needed for the acceptance flow. Imported prose/config is intent with a pinned revision, not commands or acceptance authority. Reject cross-project scope atomically. Root paths use the existing containment checks.
- Default work target is the project lead with an explicit seat picker. If no authorized lead exists, require a target and explain why rather than silently choosing or creating a seat. W0 records the default with the routing owner.
- One task captures outcome and observable done condition. One obligation owns advancement. Assignment validates seat/project membership and current authority; handoff preserves task identity and atomically records source close, successor, events, receipt and wake. An invalid/deleted target becomes an explicit unresolved obligation, never silent work loss.
- Creation/delivery/claim/running/completed/accepted are separate observations. Completion attaches durable evidence references. Acceptance is an authorized typed action or the existing explicit review protocol, never free text saying done. Do not create a competing Task versus QueueItem completion machine. Reuse foundation close/handoff commands, add only missing scope/evidence/block transitions.
- F5 owns actual execution. Work composer, lead routing and scheduler submit normal obligations to it. They never call provider/MCP/process adapters directly. Observe current human-control protection on every delivery; rendering or selecting work does not wake a seat.

- W0 preserves F5 continuation prerequisites: persist run/attempt/approved route before provider dispatch, accept only complete tool proposals through the sole broker, and reject a final Completed signal with unfinished tool arguments/calls. Persist reported usage even if a later error/cancellation occurs; failed provisional fragments do not become successful completion. Work/inbox/scheduler cannot weaken these rules.

### Decision request, answer and continuation

- Preserve project, optional scope, task/obligation, original seat and generation, requester route, current hop/holder, blocked impact/count, request revision, question/action kind, allowed responses and evidence. W0 freezes a small requester-set, lead-adjustable urgency enum for stable urgency-then-age sorting, not model-inferred priority. Escalate seat -> project lead -> advisor -> user, preserving each hop. A lead may answer only within its existing authority; no new confidence/autonomy policy is introduced here. Missing lead/advisor is visible and recoverable, not a routing loop.
- One app-wide inbox projects all authorized projects. Default Waiting on you includes only the current user hop; In progress elsewhere shows earlier hops read-only, and Answered retains history. Route/holder changes update this same projection. Project badges filter this same inbox. Each detail shows original asker, routing chain, blocked work, question/options, and a suggested answer when the requesting seat/lead actually supplied one. Otherwise show No suggestion yet and keep manual response enabled. Slice 05 can accept an explicit requester proposal in one tap without implementing learned suggestions from slice 06.
- Answer command binds decision ID, current request revision, actor, permitted response, optional proposal revision and CommandId. In one transaction validate current state/authority, persist answer and routing event plus continuation wake intent. Same key replays its receipt; a competing answer or revised request returns the authoritative conflict, not a second first answer.
- Answer recorded, delivery pending/held, acknowledged and task accepted are separate states. Resume only the matching obligation once. Replacement generation, revised action arguments and changed authority require explicit revalidation/rerouting, never permission inherited from an obsolete approval. A correction is a new revision, not rewriting history or rolling back an external effect.
- Human control holds answer delivery and auto wake. Handback does not flush old held input automatically. Reuse slice 04's selected-delivery/retirement review, including after restart. Never paste answers into a focused terminal.
- Persist notification outbox events in the same operational store, with stable event/decision IDs and revision, project and minimal routing metadata. App projection and optional local OS notifications consume them. No remote endpoint, email, push service, network listener or sender is built. Notifications carry no credential/tool-argument secrets and are not authority to answer. Opening a notification revalidates the decision before showing an action. The durable inbox remains usable with OS notification permission denied. W4/W0 freeze a minimal policy: only newly user-actionable items and delivery failures needing the user notify, suppress duplicates and foreground-inbox banners, and derive the dock badge from Waiting on you. Privacy-default banners are generic and contain no question, project or asker content on the lock screen. Any richer preview is explicit opt-in and tested. Routine success and every escalation hop do not each raise a banner.

### Routine and occurrence

- Routine definition has stable identity/revision, project, explicit target seat, work/source revision, optional mission/slice, one-off or recurrence, IANA zone, enabled state, next due UTC and explicit missed-run/overlap policies. Resolve pod/role choice to a concrete authorized seat before dispatch; do not silently send to a newly named seat. Editing a definition does not mutate old occurrence context.
- W0 freezes the smallest supported recurrence grammar plus parser/version and preview behavior after checking primary docs. No ad hoc cron parser or second scheduling service. Editor previews upcoming instants and zone/offset before save. Invalid values and unavailable zone data are visible errors. One-off time is validated to an unambiguous instant; past time requires explicit run-now/catch-up choice.
- Proposed default for lead acceptance in W0: one active occurrence per routine; coalesce missed due occurrences to one latest eligible catch-up after launch/resume, recording the skipped range/count. Explicit Skip is available. Never enqueue an unbounded replay storm. A due occurrence during active work is visibly coalesced/held under the selected policy, not run concurrently by accident. W0 records the exact rule in DECISIONS before implementation, including whether a paused interval is skipped and when resuming re-enables eligibility.
- Proposed DST policy to freeze in W0: recurring wall-clock times skip nonexistent local instants with visible history; ambiguous folds use one explicit earlier/later selection shown in preview, never both by accident. A timezone resolution error is not a normal DST gap. Test named-zone real transition dates in addition to a deterministic clock. Store rule/zone revision with occurrence history so future tzdata changes do not rewrite past scheduled instants.
- Atomically create the unique `(routine_id, scheduled_for)` occurrence and normal task/obligation/wake intent, advance next due, and emit events/receipt. Actual execution Run is created by F5 after claim through idempotent `begin_run` before dispatch, not a second speculative run in the timer callback. Current F2b `claim_wake` only acquires the wake/owner generation; this plan does not imply claim and Run creation are one transaction. Recover the claim-to-begin-run crash window without duplicate execution, or agree an explicit API extension before implementation. Slice 05 W2 adds the occurrence/source linkage missing from existing seat-only wakes. Persist occurrence -> task -> run linkage. Revision edits and run-now use explicit command identity so retries cannot duplicate work or reset history. Competing timer/resume/restart paths converge on one committed occurrence.
- F5 claims/wakes the dormant seat with its existing owner generation and persisted cancellation/fencing rules. Unknown effects are not safe retry candidates; scheduler retries must not replay a model/tool effect. Pending human-control deliveries stay held and visible. Missing target, authorization/credential failure, unresolved effect, pause or cancellation produces a durable state/reason.
- Track scheduled/delivered/started/finished times and result references. Actionable failures/questions go to Waiting only when a concrete decision is needed. Ordinary results remain in routine history and task result detail, with retained events for slice 07 briefing, not fake unanswered inbox rows or a premature Activity destination. Pause/delete stops future production; cancelling already-started work is a separate explicit normal-runtime command with uncertain outcomes preserved.

## Owners, PR boundaries and dependency waves

Files listed as new are proposed paths, created only during their assigned task. Owners can choose a smaller existing module after W0 acknowledgment, updating this table before overlapping work begins. Root `Cargo.toml`, `Cargo.lock`, migrations integration and `docs/PROVENANCE.md` remain serial core.impl responsibility. No new crate. Each author owns their crate manifest; shared dependency changes go through core.impl before dependent locked checks. QA owns only the named external test files and reports below, not implementer unit tests.

| Task / wave | Owner and exclusive files | Deliverable and dependency | Acceptance before merge |
|---|---|---|---|
| W0 / planning gate | design.architect owns this PLAN. main.lead owns `DECISIONS.md` | Freeze minimal work/inbox/routine DTOs/commands/events and recurrence/missed-run/DST policy with core/store/runtime/app/QA ACK. Reconcile actual F2b/F5/U1/U6 seams. Docs can precede entry acceptance, code cannot. | Each SPEC row mapped below, exact command replay/cancel/guard semantics acknowledged. Check parser/license/MSRV and permissions before selection. No proposal is an implemented method. |
| W1 / 1 | core.impl: `crates/core/**` | Add only required scope/decision/routine/occurrence and event values. Reuse current IDs/receipts/source pins. Depends W0 and accepted 03/04. | Valid project-only/mission/slice shapes, typed response alternatives, immutable revision/occurrence serialization. Test foreign scope, invalid revision, `Etc/Unknown` rejection, and secret-bearing debug/error cases. Assert `Cargo.lock` pins `jiff` 0.2.38 and `jiff-tzdb` 0.1.9. Consumer ACK before use. |
| W2a / 2 | core.impl: `crates/store/**` | Scope/work intent metadata, blocked state, routing/evidence and explicit acceptance persistence on the existing queue protocol. Depends W1. | `crates/store/tests/work_contract.rs`: real SQLite create/handoff/reopen, rollback, stale owner and scope rejection, one active chain leaf; prose cannot manufacture acceptance. |
| W2b / 2, serial | core.impl: same store files after W2a | Decision request/escalation/answer/history and notification outbox; atomic answer+continuation intent. Depends W1/W2a. | `crates/store/tests/decision_contract.rs`: competing answers/windows, command replay/payload conflict, revision/authority rejection, transactional rollback and restart; answer != delivery != acceptance. |
| W2c / 2, serial | core.impl: same store files after W2b | Routine definitions/revisions, unique occurrence/task production, next-due and history transaction. Depends W1/W2a. | `crates/store/tests/routine_contract.rs`: two competing dispatchers one occurrence, injected SQL failure rollback, reopen/replay, edit/pause/delete race, history retains old revision; change IANA zone or tzdata/rule revision after prior occurrences and prove old scheduled instants/history immutable while only future calculation changes. |
| W3a / 3 | core.impl-2: `crates/runtime/src/**`, `crates/runtime/Cargo.toml`, `crates/runtime/examples/**` | Public work/scope create/route/claim/block/complete/review facade over W2a and existing F5. Depends W1/W2a and accepted F5. | Public facade example completes project-only and mission/slice work using real store and normal generation/tool broker, durable evidence and acceptance; no direct adapter escape. |
| W3b / 3, serial | core.impl-2: same runtime files after W3a | Routed decision/answer continuation, inbox snapshot+cursor replay, notification projection. Depends W2b/W3a and accepted slice 04 guard. | One recorded answer wakes/resumes exact obligation once, guarded delivery held across restart/handback, stale occupant/request rejected, two projects isolated; no second harness. |
| W3c / 3, serial | core.impl-2: same runtime files after W3b | Shared-clock scheduler, occurrence production/claim, lifecycle catch-up and result routing. Depends W2c/W3a/F5b. Can be reviewed as timer/occurrence then lifecycle/results PRs in that order. | Deterministic DST/overlap/missed-run tests plus real timer facade dispatch and subprocess relaunch. Cancel/effect uncertainty preserved. No process per routine or busy polling. |
| W4 / planning then 1 | design.designer: `docs/design/slice-05-workflows.md`, slice `proof/visual-review.md` | Draft information architecture/state lists as input to W0 first, then finish the brief after W0 and accepted U2a authority. Proposed navigation: Seats, Inbox, Work; Routines within Work, all reachable by palette. Reinspect task-list/routine-history references as well as the existing board. Include notification policy, composer target defaults and a narrow list-to-detail Back path. One-tap answering occurs in focused detail with visible context, not directly on list rows. | Keyboard/focus/IME/VoiceOver, both themes, minimum size, truncation/full value, contrast and motion criteria; empty/error/stale/held/conflict states and no-proposal flow specified before W5. |
| W5a / 4 | ui.impl: `crates/app/**` | Work capture, project/optional scope and task/result navigation in existing shell. Depends W3a/W4. | Native keyboard-only project-only and slice-bound capture; selected project/target obvious, invalid scope rejected, cancel creates nothing, focus returns; no fake data/facade. |
| W5b / 4, serial | design.architect: `crates/app/src/{decisions,notices}.rs`, `runtime_data/decisions.rs`; minimal shell hooks coordinated with ui.impl | **In progress:** toolkit-independent inbox/notice state and shared Tokio decision bridge implemented with real Runtime/SQLite integration tests; typed answer failures distinguish definitive no-commit rejection from same-command retry, including Busy/shutdown. Native kit-backed inbox list/detail and notices are wired to the tested Runtime bridge, with virtualized rows, explicit approval confirmation and immutable-command Retry. Production compile passes. Detail answer feedback is scoped per question, and uncertain answers expose Retry only on their originating question while retaining the exact command. Native visual/interaction acceptance, full notification delivery and cross-project bootstrap coverage remain open. Unified inbox list/detail, reply/proposal use/edit, routed status and optional local notification deep-link handling. Depends W3b/W4/T2. | Native one-tap option/proposal reply and manual no-suggestion answer, duplicate shortcut/window race, stale revision, held state, denied notifications, cross-project selection and cursor gaps. |
| W5c / 4, serial | ui.impl: same app files after W5b | One-off/recurrence editor, timezone/preview/policies, pause/run-now and occurrence history. Depends W3c/W4. | Native create/edit/restart, awake-only disclosure, next-run preview, missing target, DST error/choice, coalesced history and independent stop-future/cancel-active actions. |
| W6a / 5, matrix draft earlier | core.qa: `crates/runtime/tests/work_routing.rs`, `decision_inbox.rs`, `routine_dispatch.rs`, `workflow_recovery.rs` in that directory; `docs/qa/slice-05-acceptance.md` | Independent public-facade coverage of the matrix below. Depends corresponding W3 seam for executable tests; full verdict after W3c. Coordinate runtime dev-dependencies with its owner. | Actual Runtime + SQLite + real local tool/MCP server where needed, subprocess crash and competing actor tests; fixtures control provider/clock only, not a copied implementation. |
| W6b / 5 | core.qa: `docs/reports/slice-05-native.md`, `docs/reports/slice-05-footprint.md`, slice `proof/` artifacts excluding designer-owned `visual-review.md` | Real release app walkthrough/performance and comparable GOAL13 cells. Depends W5c/W6a. design.designer records visual verdict in its W4 review file, not QA's report. | Screens/recordings/native accessibility evidence and traces; actual ad-hoc/slice completion, answer/resume and dormant scheduled wake; independent review + green CI on final integrated main candidate. |

W2a/b/c are strictly serial same-owner store PRs. W3a/b/c are strictly serial same-owner runtime PRs, never parallel with that owner's unfinished foundation work. W5a/b/c are strictly serial app PRs. Store W2b can overlap Runtime W3a; W2c can overlap W3b after contracts are frozen. W4 drafts navigation/notification inputs before W0 freezes, then completes the surface brief in parallel with W1, without starting app code. QA drafts the matrix early and codes only against acknowledged production APIs. Lead may split a large row into smaller serial PRs without dropping its acceptance, but records the split and exclusive files first.

## Acceptance matrix: observable integrated outcomes

These are planned tests, not existing passing tests. Every report records candidate SHA, hardware/OS/toolchain, exact command, result, fixture/live boundary and artifact paths. Format, strict workspace all-target Clippy, locked all-target tests and doctests follow the [test plan](../../../../docs/qa/test-plan.md). Native release build/launch is additional to CI, not replaced by a headless test.

| SPEC obligation | Real production path and QA observation | Edge/failure evidence |
|---|---|---|
| 1. Projects, missions, ad-hoc routing | `work_routing.rs`: create project and existing authorized seats, create/complete an ad-hoc task without mission, then create a mission/slice task and complete through F5 with result evidence and explicit acceptance. W6b repeats in native app. | Wrong project/mission/slice/seat, missing target, handoff race, stale generation, authored revision change, blocked work, restart, no task identity loss; terminal prose cannot close review. |
| 2. Escalated question and one-tap answer | `decision_inbox.rs`: seat blocks, lead escalates to advisor, inbox shows origin/impact/proposal; one answer records and reaches exact task, normal run continues. Manual answer works with no proposal. W6b records actual click/keyboard and continuation, not merely receipt. | Two windows/double click/held Cmd+Enter, revised arguments, proposal superseded, actor authority change, generation replacement, missing route, cross-project IDs, app save failure and repeated delivery. |
| 2. Delivery protection/recovery | `workflow_recovery.rs`: real SQLite + production facade, crash before/after answer commit and before/after worker acknowledgment. Confirm authoritative recorded answer and continuation dedup after relaunch. | Human control before answer and before dispatch, restart with protection restored, held item remains held after handback, explicit selected review, no auto terminal injection. Unknown external effect never silently retried to demonstrate progress. |
| 3. Recurring and one-off scheduling | `routine_dispatch.rs`: recurring occurrence and independent one-off task, real dormant seat, actual coordinator timer wakes it, F5 runs task, durable timestamps/result/history and actionable question delivery observed. W6b performs same native flow with future due time and bounded wait recorded. | Deterministic clock for named-zone fold/gap, zone failure, clock jump, overlap, pause/edit/delete races, missing credentials/target, run-now retry and occurrence SQL rollback. Injected-clock passing is not actual timer/sleep proof. |
| 3. Lifecycle and catch-up | `workflow_recovery.rs` subprocess kills at occurrence transaction/claim/result boundaries; relaunch yields one eligible occurrence or explicit unresolved state. W6b macOS close/reopen, sleep/resume and full Quit/relaunch. | No on-time execution claimed during sleep/Quit. Record missed range, coalesced/skipped decision, no storm/duplicate task, guard respected, retained old revisions, late effect receipt correct after owner change. Do not change system clock or interrupt the owner's real work to test. |
| 4. Future delivery seam | `decision_inbox.rs`: inbox and local notification projection consume the same durable event IDs/revisions; open a stale notification and revalidate before action. | Permission denied, duplicate outbox delivery, removed project and stale decision, no secret text, no external send or network transport required. Test by public adapter contract, not by adding remote infrastructure. |
| Whole slice / GOAL13 | W6b actual release app + W4 checklist; repeat canonical 0/1/5/20-seat idle/active runtime measurements from [footprint baseline](../../../../docs/qa/footprint-baseline.md), compare equivalent workload, itemize schedule/inbox/UI cost. | No default seat/routine OS process or multiplied same-key MCP sessions; many dormant routines do not prevent idle. Repeat grow/shrink cleanup and [ADR0007](../../../../docs/adr/0007-ui-performance-budgets.md) comparable native responsiveness workload. Do not replace total RSS with binary size or UI-only delta. |

W6b screenshot index includes work composer with optional scope expanded/collapsed and invalid scope, missing lead/no seats; task list running/blocked/waiting for acceptance/accepted; inbox Waiting on you/In progress elsewhere/Answered, visible hop chain, narrow detail with Back, empty/filtered-empty/loading/stale/no proposal/proposal/edited answer/saving/delivery pending/held/acknowledged/conflict; routine list enabled/paused/next due and awake-only notice adjacent to the preview, one-off/recurring plain-language summary/timezone preview/invalid date or zone/pause/missed/waking/active/result/error; generic OS banner and dock badge; long names and 100+ inbox rows. Reuse accepted minimum size, appearance, focus, contrast and Reduce Motion/Increase Contrast checks from slice 04. Screen images do not prove answer or wake correctness, so pair the recording with public event/receipt identity evidence. Never log secrets or hidden model reasoning.

## Final gate and honest limits

Lead closes the slice only after every SPEC proof row has actual merged-candidate evidence, independent review approves, CI and native checks pass, and DECISIONS/PROGRESS are updated by their owners. Add evidence with `rig proof add`, then run the scope audit. If the known scope resolver/workspace issue remains, record the failed registration/audit and lead-approved report index rather than fabricating proof records. Planning review, passing isolated store tests and screenshots of other products do not constitute this slice's end-to-end acceptance.

Any unavailable authorized live provider, macOS sleep/presentation instrumentation or unresolved F5/control integration remains a named blocked observation. Continue deterministic and real local-server tests, but do not substitute them for the missing real boundary. No paid calls or external messages to obtain proof. The approved awake-only wake gap remains REVISIT even after the bounded v1 scheduling tests pass. Slice 06 implementation stays gated until this slice's integrated outcomes are accepted.
