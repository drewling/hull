# Progress: Hull v2

## Current state

Build specifications reconciled on 2026-10-25 against current main and the one-switch autonomy. Implementation is queued after V1 slice 12, slice 04 acceptance and Open nits, in that order, not parked at specification. All slice proof boxes remain unchecked. The preserved slice10-contract branch is merged as input. The only V1 document change is the approved build queue.

## Ordered next steps

1. **01 Skills and commands.** Discover and load existing skills, expand named commands visibly, then wire the same discovery and invocation into app/CLI.
2. **02 Hooks.** Normalize the supported configuration, run the six event types through existing process ownership, then show their honest results and failures.
3. **03 Web search.** Add source-attributed search/fetch with provider fallback, then show citations, truncation and clear unavailable results in app/CLI.
4. **Documentation pass.** Complete the checklist below against shipped behavior and current captures after polish. No implementation or screenshot claim is made by this specification.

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
