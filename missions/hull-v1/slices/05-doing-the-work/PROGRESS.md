# Progress: Doing the work

State 2026-10-24: in progress.

## Built

- Core and Store: work, decisions, routine definitions, immutable revisions and occurrences, execution admission, replay and fencing.
- Runtime: routed decision commands and reads, work routing with User-only acceptance, routine create/edit/pause/delete/run-now and bounded reads, with a typed projection of the stored revision-pinned `next_due`. Recurrence expansion and scheduled firing remain design-only.
- App: native decisions inbox with project grouping, exact unanswered count projection, typed answer outcomes, Retry on unknown commit, J/K navigation, conservative Enter acceptance, notices, and session-local Snooze with toast and Undo. Session snooze resets on restart; persisted snooze remains a follow-up.
- App: New Work composer model and GPUI view module with per-project drafts, plain-text Run now routing, auto or eligible-seat assignment, and Schedule hidden until the routine scheduler is implemented. Runtime submission retains the same command ID on retry and reports confirmed task identity. AppShell mounts the composer on Cmd-N, preserves drafts on close, and shows a notice only after confirmed start.
- QA: `ad_hoc_work_and_decision_continuation_follow_runtime_flow` verifies CLI ad-hoc work creation, Auto seat assignment, queued status/listing, a CLI ad-hoc send and persisted transcript, mission-slice work completion with evidence, and one-tap resolution of a blocked task. The CLI answer commits a continuation wake, and `hull run` dispatches it to the fake provider; routine waking remains unproven.
- Provider controls: `ProviderRequest` carries optional effort; OpenAI Responses and Anthropic Messages adapters map effort, while both honor `max_output_tokens`. `hull seat send` accepts `--effort` and `--max-output-tokens`, with per-route defaults from `provider-routes.json`. Fake request-mapping and CLI acceptance tests pass. On 2026-10-24, the gated Hull OAuth CLI acceptance passed with Luna (`gpt-6-luna`, low effort, 128-token cap) returning `Hi! How can I help?` and Haiku (`claude-haiku-5-5`, low effort, 128-token cap) returning `Hi! How can I help you today?`. Both sends completed and were not held, using disposable Runtime data and copied OAuth credential references.

## Acceptance gaps

- Recurrence expansion, real next-run calculation and scheduled firing that wakes a dormant seat remain unimplemented and are not acceptance-proven.
- Mission and routine CLI management now exists, including `hull work create`, `hull work list`, and `hull work status`. Ad-hoc work creation follows the New Work composer’s Auto seat eligibility and is reported as queued. Composer Start currently does not start a provider run; app-side dispatch, scheduled routine waking, and live provider execution from the composer remain unproven.
- Real-provider verification for provider controls passed through the Hull CLI on 2026-10-24 for both configured OAuth routes. The test is opt-in with `HULL_RUN_REAL_PROVIDER_ACCEPTANCE=1` and `HULL_REAL_PROVIDER_AUTH_DIR` pointing to a Hull data directory containing `provider-routes.json` and `provider-auth.json`; test records and transcripts use a disposable directory.

## Next, in order

1. Complete the user-visible routines capability: persistence, shared Runtime scheduler and wake path, Routines screen, New Work Schedule control, and fresh-project Auto seat eligibility.
2. Validate scheduled civil-time resolution, firing, dormant-seat wake, and provider execution, then capture the end-to-end workflow.
