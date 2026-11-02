# Progress: Hull v2

## Current state

Slice 06 Batch 1 implementation is partial. Runtime removes the implicit route-set deadline and route/fallback count ceilings, retains bounded provider-route config input, route validation and explicit cancellation, and supports configurable per-route connection and per-hook timeouts without the former one-day hook ceiling. Public project writes accept content above the former 1 MiB admission ceiling with staged writes and visible undo-unavailable outcomes, and multi-file patches persist before-images with a startup recovery journal. Chunked large-file read/edit/write/patch handling and complete crash-boundary and worker recovery proof remain; this is not slice acceptance.

2026-10-26 15:43 authorization supersedes the blanket feature pause: assigned nonoverlapping work may proceed before B11 and the final documentation sweep. Current queue: compaction design, unlimited-default verification, then [06 Remove work-blocking limits](slices/06-remove-work-blocking-limits/SPEC.md). Main-lead coordinates build owners and overlapping files. Publishing this contract does not prove limits removed or activate every queued feature. The [quality-pass plan](QUALITY-PASS.md) retains unfinished quality work and the final code-aligned docs sweep last. Existing branches and sessions stay intact.

Build specifications reconciled on 2026-10-25 against current main and the one-switch autonomy. Implementation is queued after V1 slice 12, slice 04 acceptance and Open nits, in that order, not parked at specification. All slice proof boxes remain unchecked. The preserved slice10-contract branch is merged as input. The only V1 document change is the approved build queue.

## Ordered next steps

Core-impl-3 continues [Slice 06 batch 2](slices/06-remove-work-blocking-limits/PROGRESS.md) CLI transcript traversal; the Claude CLI provider work in #666 is stopped. Hull retains its direct Anthropic subscription-OAuth and API-key adapters.

1. **01 Skills and commands.** Discover and load existing skills, expand named commands visibly, then wire the same discovery and invocation into app/CLI.
2. **02 Hooks.** Normalize the supported configuration, run the six event types through existing process ownership, then show their honest results and failures.
3. **03 Web search.** Add source-attributed search/fetch with provider fallback, then show citations, truncation and clear unavailable results in app/CLI.
4. **03b Model change at turn end.** [SPEC](slices/03b-model-change/SPEC.md), [steps](slices/03b-model-change/PROGRESS.md): the model picker records a pending provider/model and applies it after the current admitted turn, without interrupting work.
5. **04 Agent-run team.** [SPEC](slices/04-agent-run-team/SPEC.md), [steps](slices/04-agent-run-team/PROGRESS.md): lead-only tools reuse existing team/work commands, default lead prompt and live reversible sidebar changes. Depends on the Pod entity and mission/slice projection PRs. No seat-count or seat spend cap, including agent-created seats, and no separate HR agent.
6. **05 The operator.** [SPEC](slices/05-operator/SPEC.md), [steps](slices/05-operator/PROGRESS.md): one operator handles staffing, repairs and app restart from a second headless `hull` process on the same store and harness. After 04 and 05 are built, design-architect reports the diff against architecture docs as a review, not a gate.
7. **06 Remove work-blocking limits.** [SPEC](slices/06-remove-work-blocking-limits/SPEC.md), [steps](slices/06-remove-work-blocking-limits/PROGRESS.md): four batches remove work ceilings and silent cutoffs while retaining disclosed protocol/resource bounds. The current authorization above permits coordinated nonoverlapping work without waiting for B11/final docs.
8. **07 Repository and team friction.** [SPEC](slices/07-repository-and-team-friction/SPEC.md), [steps](slices/07-repository-and-team-friction/PROGRESS.md): design-architect inventories and proposes evidence-backed Markdown, navigation, naming, structure and coordination improvements. Queued after current quality/features, with genuinely non-overlapping idle inventory allowed. No active work pauses, moves or deletions now.
9. **Documentation pass.** Complete the checklist below against shipped behavior and current captures after polish. Include pending model changes, agent-managed teams and the one same-store operator. No implementation or screenshot claim is made by this specification.

## Documentation pass

The single checklist carried forward from V1 #486. This PR only specifies the pass, it does not rewrite V1 documents.

- [ ] `GOAL-V2.md`: reconcile skills, commands, hooks, web research and any approved harness extensions with what shipped.
- [ ] `PRODUCT.md`: explain the actual team workflow and the V1/V2 boundary.
- [ ] `docs/design/ia.md`: document the shipped command discovery, oversight and any approved composer modes, with current reference patterns.
- [ ] `docs/architecture/domain.md` and `docs/architecture/foundation-interfaces.md`: describe durable harness state and extension seams that actually exist.
- [ ] `docs/architecture/autonomy.md`: apply the one-switch contract to new tools without restoring removed gates.
- [ ] `docs/qa/test-plan.md`: map real-app and CLI evidence for the finished harness and V2 flows, reusing worthwhile existing checks.
- [ ] `README.md` and user-facing usage docs: refresh onboarding, commands and screenshots from the running polished app.

## Acceptance gaps

No skill/command, hook or web-search acceptance has been demonstrated for V2. Planned requirements are not working capabilities. The normal build, review and UI-quality process applies when implementation begins; this adds no gate or mandatory new test suite.
