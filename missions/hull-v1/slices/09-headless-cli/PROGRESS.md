# Progress: Headless CLI

State: in progress.

## Built

- The `hull` CLI uses the shared Runtime for seat, work, project and provider operations. It supports one-shot prompts, JSON/stream output, `work create/list/status`, seat inspection and send, and bounded context/usage inspection.
- Headless work can resume after interruption without blindly replaying a dispatch. Authored input and route selection are persisted separately from the wake/run; dispatch validates inputs before claiming, and receipts fence retries.
- Provider output-limit stops remain typed and do not dispatch partial tool calls or commit a partial assistant answer. Child processes inherit the intended HOME for the tested CLI/Shell path.

## Acceptance gaps

- Focused no-provider coverage now checks foreground startup reconciliation of a persisted run with an expired owner. The acceptance-head journey for `hull run`, `seats --json` and `seat send` remains open, including actual kill and restart without redispatch and reconciliation of SIGKILL/fake-provider coverage with the current SPEC proof.
- Verify Slice 10's opt-in per-seat loop limit and single tools-off landing call through the CLI; one-shot start does not prove this behavior.
- Finish formatting, strict Clippy, tests, independent review and merge evidence for the slice. No current-head acceptance is implied by historical command runs.
- Headless Keychain behavior remains to be checked on the next macOS acceptance run without modifying saved credentials.

## Next

Run the focused restart/no-redispatch journey on the acceptance head, then complete Slice 10 loop-cap coverage and review.
