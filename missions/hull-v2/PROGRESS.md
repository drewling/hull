# Progress: Hull v2

## Current state

Slice 06 has partial implementation across all four batches. For example, provider route ceilings are removed, public project writes accept content above the former 1 MiB admission ceiling, and the CLI can resume transcript history with a cursor. Large streamed edits and patches, complete scan and work traversal, and representative acceptance remain open. See [Slice 06 progress](slices/06-remove-work-blocking-limits/PROGRESS.md) for the detailed evidence and limits.

Through main `565e932f`, a trusted project lead can create missions with a transactional authority fence (#1128), and command discovery no longer stops at 384 candidates (#1131). Project writes above 1 MiB (#1125), normal permissions for new patch files (#1126), and the cursor-resumable CLI transcript path (#1108) are shipped increments, not complete batch acceptance. The remaining recent main merges include a working-directory fence regression (#1132), a routine-restart regression (#1118), and an automatic-answer test correction (#1129); these do not establish real-model acceptance. #1130 updated this overview. The other recent merges affect V1 user-model, transcript UI or Slice 13 evidence, as recorded in [V1 progress](../hull-v1/PROGRESS.md).

The 2026-10-26 15:43 authorization superseded the blanket feature pause: assigned nonoverlapping work may proceed before B11 and the final documentation sweep. Main-lead coordinates build owners and overlapping files. This authorization does not prove limits removed or activate every queued feature. The [quality-pass plan](QUALITY-PASS.md) retains unfinished quality work and the final code-aligned docs sweep last.

Build specifications were reconciled on 2026-10-25. V2 implementation has since begun: the slice progress files distinguish shipped increments and scoped evidence from the remaining acceptance gaps. All slice proof boxes remain unchecked. Slice 04's first-cut lead-instruction conflict case now has a focused Store regression: newer authored bytes written after staging survive installation as a `TargetChanged` conflict, while the portable source revision remains unchanged. See [Slice 04 progress](slices/04-agent-run-team/PROGRESS.md); broader workspace and restart proof remains open. The preserved slice10-contract branch was merged as input.

## Ordered next steps

The Slice 06 CLI transcript continuation increment merged in #1108; broader batch acceptance remains open. Claude CLI provider work in #666 is stopped. Hull retains its direct Anthropic subscription-OAuth and API-key adapters.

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

- [ ] KEEP `GOAL-V2.md`: reconcile skills, commands, hooks, web research and any approved harness extensions with what shipped.
- [ ] SIMPLIFY `PRODUCT.md`: one short paragraph, not a rewrite. explain the actual team workflow and the V1/V2 boundary.
- [ ] KEEP `docs/design/ia.md`: document the shipped command discovery, oversight and any approved composer modes, with current reference patterns.
- [ ] SIMPLIFY `docs/architecture/domain.md` and `docs/architecture/foundation-interfaces.md`: fix only lines that are now wrong, no new sections. describe durable harness state and extension seams that actually exist.
- [ ] SIMPLIFY `docs/architecture/autonomy.md`: one line saying new tools have no extra gates. apply the one-switch contract to new tools without restoring removed gates.
- [ ] CUT `docs/qa/test-plan.md`: a mapping doc nobody builds from, the PR bodies hold the evidence. map real-app and CLI evidence for the finished harness and V2 flows, reusing worthwhile existing checks.
- [ ] KEEP `README.md` and user-facing usage docs: refresh onboarding, commands and screenshots from the running polished app.

## Acceptance gaps

No skill/command, hook or web-search acceptance has been demonstrated for V2. Planned requirements are not working capabilities. The normal build, review and UI-quality process applies when implementation begins; this adds no gate or mandatory new test suite.
