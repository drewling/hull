# Progress: Headless CLI

State: in progress. Mini-requirement 2 was corrected on 2026-11-04 to remove the CLI seat-stop command, which the parser rejects. Slice 14 later removed the redundant rejection-only parser test. This follow-up clarifies first-use pipe guidance for missing provider routes and empty prompts; validation is pending.

In `crates/runtime/src/bin/hull.rs`, human `hull auth status` renders a configured saved route as `openai (main): signed in` and an unconfigured provider as `anthropic: not configured`, without token expiry. The JSON status retains `expires_at_unix_seconds` for scripts. Test `auth_status_shows_sign_in_state_without_token_expiry` asserts the human output with an expiry-bearing input; no real auth operation was run for this docs update. The implementation commit `ec3b0bd87` is in current staging.

## Acceptance gaps

- Verify Slice 10's opt-in per-seat loop limit and single tools-off landing call through the CLI; one-shot start does not prove this behavior.
- Finish formatting, strict Clippy, tests, independent review and merge evidence for the slice. No current-head acceptance is implied by historical command runs.
- Headless Keychain behavior remains to be checked on the next macOS acceptance run without modifying saved credentials.

## Next

Run the remaining acceptance-head `hull run`, `seats --json`, and `seat send` journey, including actual kill/restart without redispatch. Reconcile the combined evidence with the SPEC proof, then complete Slice 10 loop-cap coverage and review.
