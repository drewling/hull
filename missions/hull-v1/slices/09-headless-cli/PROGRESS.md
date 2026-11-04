# Progress: Headless CLI

State: in progress. Mini-requirement 2 was corrected on 2026-11-04 to remove the CLI seat-stop command, which the parser rejects; its regression test remains.

## Acceptance gaps

- Focused no-provider coverage now checks foreground startup reconciliation of a persisted run with an expired owner. The acceptance-head journey for `hull run`, `seats --json` and `seat send` remains open, including actual kill and restart without redispatch and reconciliation of SIGKILL/fake-provider coverage with the current SPEC proof.
- Verify Slice 10's opt-in per-seat loop limit and single tools-off landing call through the CLI; one-shot start does not prove this behavior.
- Finish formatting, strict Clippy, tests, independent review and merge evidence for the slice. No current-head acceptance is implied by historical command runs.
- Headless Keychain behavior remains to be checked on the next macOS acceptance run without modifying saved credentials.

## Next

Run the focused restart/no-redispatch journey on the acceptance head, then complete Slice 10 loop-cap coverage and review.
