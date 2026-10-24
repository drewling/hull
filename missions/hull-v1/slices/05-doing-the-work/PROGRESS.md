# Progress: Doing the work

State 2026-10-24: in progress.

## Built

- Core and Store: work, decisions, routines and occurrences, execution admission, replay and fencing.
- Runtime: routed decision commands and reads, work routing with User-only acceptance, routine scheduler boundary (awake-only, catch-up coalescing, Jiff named zones).
- App: native decisions inbox with project grouping, exact unanswered count projection, typed answer outcomes, Retry on unknown commit, J/K navigation, conservative Enter acceptance, notices, and session-local Snooze with toast and Undo. Session snooze resets on restart; persisted snooze remains a follow-up.
- App: New Work composer model and GPUI view module with per-project drafts, plain-text Run now routing, auto or eligible-seat assignment, and visible Schedule-unavailable state. Runtime submission retains the same command ID on retry and reports confirmed task identity. AppShell mounts the composer on Cmd-N, preserves drafts on close, and shows a notice only after confirmed start.
- QA: `slice05_cli_fake_provider_acceptance_and_explicit_api_gaps` verifies a CLI ad-hoc send and persisted transcript, mission-slice work completion with evidence, and a one-command CLI decision answer using a TempDir and fake provider. It does not prove automatic seat continuation or routine waking.
- Provider controls: `ProviderRequest` carries optional effort; OpenAI Responses and Anthropic Messages adapters map effort, while both honor `max_output_tokens`. `hull seat send` accepts `--effort` and `--max-output-tokens`, with per-route defaults from `provider-routes.json`. Fake request-mapping and CLI acceptance tests pass. The authorized Luna CLI smoke returned a provider authentication error; no key was exposed and no retry was made.

## Acceptance gaps

- The CLI decision answer currently submits no continuation wake, so automatic seat resumption is not proven by this path. Add the continuation API before claiming that proof-contract item.
- Routine domain types exist, but there is no Runtime/Store routine persistence and scheduler command path or CLI routine command in this checkout. The routine-wakes-dormant-seat proof remains blocked on that implementation.
- The acceptance test creates mission and slice work through Runtime because the CLI has no mission, slice, or work creation commands yet.
- Real-provider verification for provider controls is incomplete: the one authorized OpenAI Luna CLI run failed authentication, and no Anthropic API key was present for the optional Haiku run.

## Next, in order

1. Make an answered inbox decision commit a continuation wake that `hull run` dispatches.
2. Routine API: create, edit, pause, delete, run-now, and next-run preview with persisted Runtime/Store behavior and tests.
3. Routines screen: list per project, New, Run now, Pause, Edit, next-run preview.
4. End-to-end proof in the release app: ad-hoc task and a mission slice complete, one-tap answer continues the seat, a routine wakes a dormant seat.
