# Progress: Hull v2

## Current state

Slice 06 has partial implementation across all four batches. For example, provider route ceilings are removed, public project writes accept content above the former 1 MiB admission ceiling, and the CLI can resume transcript history with a cursor. Large streamed edits and patches, complete scan and work traversal, and representative acceptance remain open. See [Slice 06 progress](slices/06-remove-work-blocking-limits/PROGRESS.md) for the detailed evidence and limits.

Through main `565e932f`, a trusted project lead can create missions with a transactional authority fence (#1128), and command discovery no longer stops at 384 candidates (#1131). Project writes above 1 MiB (#1125), normal permissions for new patch files (#1126), and the cursor-resumable CLI transcript path (#1108) are shipped increments, not complete batch acceptance. The remaining recent main merges include a working-directory fence regression (#1132), a routine-restart regression (#1118), and an automatic-answer test correction (#1129); these do not establish real-model acceptance. #1130 updated this overview. The other recent merges affect V1 user-model, transcript UI or Slice 13 evidence, as recorded in [V1 progress](../hull-v1/PROGRESS.md).

The 2026-10-26 15:43 authorization superseded the blanket feature pause: assigned nonoverlapping work may proceed before B11 and the final documentation sweep. Main-lead coordinates build owners and overlapping files. This authorization does not prove limits removed or activate every queued feature. Unfinished quality work and the final code-aligned docs sweep are in [NOTES](NOTES.md).

Build specifications were reconciled on 2026-10-25. V2 implementation has since begun: each slice's SPEC and PROGRESS distinguish completed proof from remaining acceptance gaps. Slice 04's first-cut lead-instruction conflict case now has a focused Store regression: newer authored bytes written after staging survive installation as a `TargetChanged` conflict, while the portable source revision remains unchanged. See [Slice 04 progress](slices/04-agent-run-team/PROGRESS.md); broader workspace and restart proof remains open. The preserved slice10-contract branch was merged as input.

## Ordered next steps

The Slice 06 CLI transcript continuation increment merged in #1108; broader batch acceptance remains open. Claude CLI provider work in #666 is stopped. Hull retains its direct Anthropic subscription-OAuth and API-key adapters.

1. **01 Skills and commands.** [SPEC](slices/01-skills-and-commands/SPEC.md), [progress](slices/01-skills-and-commands/PROGRESS.md): discover and load skills and expand named commands through app/CLI.
2. **02 Hooks.** [SPEC](slices/02-hooks/SPEC.md), [progress](slices/02-hooks/PROGRESS.md): run supported events and show their honest results and failures.
3. **03 Web search.** [SPEC](slices/03-web-search/SPEC.md), [progress](slices/03-web-search/PROGRESS.md): source-attributed search and fetch with provider fallback and honest failure reporting.
4. **03b Model change at turn end.** [SPEC](slices/03b-model-change/SPEC.md), [steps](slices/03b-model-change/PROGRESS.md): the model picker records a pending provider/model and applies it after the current admitted turn, without interrupting work.
5. **04 Agent-run team.** [SPEC](slices/04-agent-run-team/SPEC.md), [steps](slices/04-agent-run-team/PROGRESS.md): lead-only tools reuse existing team/work commands, default lead prompt and live sidebar/briefing changes. Team-change undo is cut for alpha; file undo stays. Depends on the Pod entity and mission/slice projection PRs. No seat-count or seat spend cap, including agent-created seats, and no separate HR agent.
6. **05 The operator.** [SPEC](slices/05-operator/SPEC.md), [steps](slices/05-operator/PROGRESS.md): one operator handles staffing and repairs in the app Runtime and is intended to restart the app through the existing lifecycle, with one Store host at a time. Restart and next-start settlement remain unproven. After 04 and 05 are built, design-architect reports the diff against architecture docs as a review, not a gate.
7. **06 Remove work-blocking limits.** [SPEC](slices/06-remove-work-blocking-limits/SPEC.md), [steps](slices/06-remove-work-blocking-limits/PROGRESS.md): four batches remove work ceilings and silent cutoffs while retaining disclosed protocol/resource bounds. The current authorization above permits coordinated nonoverlapping work without waiting for B11/final docs.
8. **07 Repository and team friction.** [SPEC](slices/07-repository-and-team-friction/SPEC.md), [steps](slices/07-repository-and-team-friction/PROGRESS.md): design-architect inventories and proposes evidence-backed Markdown, navigation, naming, structure and coordination improvements. Queued after current quality/features, with genuinely non-overlapping idle inventory allowed. No active work pauses, moves or deletions now.
9. **Documentation pass.** Complete the checklist below against shipped behavior and current captures after polish. Include pending model changes, agent-managed teams and the one same-store operator. No implementation or screenshot claim is made by this specification.

## Documentation pass

The single checklist carried forward from V1 #486. This PR only specifies the pass, it does not rewrite V1 documents.

- [x] `GOAL-V2.md`: clarified that some implementation increments have shipped but no V2 slice has passed acceptance. The planned scope remains intact.
- [x] `PRODUCT.md`: one short paragraph now describes the shipped V1 workflow and the partial, unaccepted V2 boundary.
- [ ] OPEN: `docs/design/ia.md`: document the shipped command discovery, oversight and any approved composer modes, with current reference patterns.
- [x] `docs/architecture/domain.md` and `docs/architecture/foundation-interfaces.md`: corrected stale routine/user-model, restart, and seat-view boundary wording. No sections were added.
- [x] `docs/architecture/autonomy.md`: added the one-switch rule for new tools without adding per-tool approval gates.
- [ ] OPEN: `README.md` and user-facing usage docs: refresh onboarding, commands and screenshots from the running polished app.

## Acceptance gaps

Acceptance is tracked in each linked slice SPEC and PROGRESS. Skill/command and hook proof still has open boxes; web-search proof boxes record completed evidence. Planned requirements are not working capabilities. The normal build, review and UI-quality process applies; this adds no gate or mandatory new test suite.
