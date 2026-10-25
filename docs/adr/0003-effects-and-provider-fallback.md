---
title: Persist identity before effects and separate generation retries
created_at: 2026-10-21
kind: adr
---

# ADR 0003: Persist identity before effects

Disposition: accepted 2026-10-21.

Open foundation items: prove effect uncertainty/reconciliation, bounded provider fallback and cost attribution through the real harness. Acceptance of the decision is not an implementation pass.

## Context

Provider fallback and restart must keep work moving without repeating tool effects. [Codex's approval boundary](https://github.com/openai/codex/blob/c7234c1174b27d9c55199fba0d546dc27d1b0415/codex-rs/core/src/tools/approvals.rs) explicitly carries identity, permissions and execution environment. [Rig's streaming contract](https://github.com/0xPlaygrounds/rig/blob/65aec1ffd8d3545596cdbce15962a2724dbeac74/crates/rig-agent/src/agent/streaming.rs) distinguishes provisional fragments and committed calls/results. Both were inspected by the harness researcher on 2026-10-21. The local jcode routing/cancellation seams are documented in that research, not blindly imported here.

## Accepted decision

A task/run owns stable attempt and effect identities. Persist each attempt route before request dispatch. Persist each complete tool call, input hash, owner generation and authorization reference before execution. Commit its correlated result afterward. An interrupted external call with no trusted result is unknown, not failed-safe-to-retry. Reconcile receipts/idempotency keys or require an explicit resolution. Do not promise external exactly-once execution.

Provider retry/failover creates another generation attempt over the same recoverable work. It never automatically replays completed or unknown effects. Use a primary seat route, optional task-type override and ordered approved fallbacks. Routes include endpoint/model/credential identity, required capabilities and disclosure scope. Transient failures may use bounded retry with validated Retry-After and an overall deadline. Invalid requests and broken credentials need typed handling, not infinite sibling-model retries.

Fallback uses only routes explicitly configured for the run and cannot widen spending authority or required capabilities. Ordinary in-project data does not need a separate route disclosure approval; user-model source disclosure remains a separate, later autonomy item. Exhausted routes become durable actionable work. Actual provider coverage and prices require current implementation checks, not a promise inherited from source projects. Keep usage/reporting distinct from estimated costs and pin the price-catalog revision per attempt.

Cancellation/takeover stops new dispatch and fences local writes. It cannot revoke an already-issued remote effect. Human control uses an explicit epoch and typing guard. Reconcile outstanding effects before automatic continuation. [Runtime contract](../architecture/durability-and-events.md), [authority contract](../architecture/domain.md).

## Alternatives and consequences

Reject resending an entire turn on every outage, provider-error-as-tool-failure and PID-only ownership. These shortcuts erase the failure window that matters. Tradeoff: some uncertain operations must pause while unrelated work continues, but the app stays truthful and does not duplicate irreversible actions.

## Acceptance

Foundation must exercise real local tools plus deterministic provider fault fixtures: 429, invalid request, expired credential, outage, midstream disconnect, cancellation and restart after effect dispatch. Assert owner fencing, no duplicate local effect, preserved unknown outcome and non-duplicated usage. Later takeover QA adds races between automatic messages and human composition. Planned tests are in [validation.md](../architecture/validation.md), not implemented by this ADR.
