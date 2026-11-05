# Progress: Headless CLI

State: in progress. Mini-requirement 2 was corrected on 2026-11-04 to remove the CLI seat-stop command, which the parser rejects; its regression test remains. This follow-up clarifies first-use pipe guidance for missing provider routes and empty prompts; validation is pending.

In `crates/runtime/src/bin/hull.rs`, human `hull auth status` renders a configured saved route as `openai (main): signed in` and an unconfigured provider as `anthropic: not configured`, without token expiry. The JSON status retains `expires_at_unix_seconds` for scripts. Test `auth_status_shows_sign_in_state_without_token_expiry` asserts the human output with an expiry-bearing input; no real auth operation was run for this docs update. The implementation commit `ec3b0bd87` is in current staging.

## Acceptance gaps

- Focused no-provider coverage now checks foreground startup reconciliation of a persisted run with an expired owner. The foreground pipe also releases the idle-check owner lease after each successful reconciliation, allowing a one-off routine that becomes due on a later tick to claim and dispatch its wake. Fake-provider regressions cover both an already-overdue routine and one due after an earlier idle-check tick; the Runtime library suite passed 521 tests. This is focused bug coverage, not the acceptance-head journey for `hull run`, `seats --json` and `seat send`, which remains open, including actual kill and restart without redispatch and reconciliation of SIGKILL/fake-provider coverage with the current SPEC proof.
- Verify Slice 10's opt-in per-seat loop limit and single tools-off landing call through the CLI; one-shot start does not prove this behavior.
- Finish formatting, strict Clippy, tests, independent review and merge evidence for the slice. No current-head acceptance is implied by historical command runs.
- Headless Keychain behavior remains to be checked on the next macOS acceptance run without modifying saved credentials.

## Next

Run the focused restart/no-redispatch journey on the acceptance head, then complete Slice 10 loop-cap coverage and review.
