# Repository cleanup

## Scope refreshed on 2026-10-27

Refreshed against `origin/main` at `f97b6278` before editing. This PR covers two confirmed overlapping Store scenarios from the wider cleanup audit. It is a focused tranche, not completion of the repository-wide audit.

- Removed `transaction_replay::usage_deduplicates_and_upgrades_report_revision_after_takeover`. `transactions::usage_reports_upgrade_monotonically_with_revision_and_attempt_authority` already covers estimated-to-reported and unknown-to-estimated revisions, duplicate suppression, command receipt replay, stale-owner rejection, and conflicting downgrade/status changes.
- Consolidated `transactions::transcript_commit_uses_immutable_run_fence_after_release_and_handoff` into `transaction_replay::transcript_sequence_is_unique_and_original_run_fence_survives_terminal_handoff`. The retained scenario covers release and handoff, the original run fence accepting later sequence output, exact receipt replay, duplicate content under a new command, changed-payload rejection without cursor mutation, and persisted transcript/event state after reopen.

## Accounting

- `store_acceptance` integration target: 146 tests before, 144 after.
- Tests deleted: 2 redundant scenarios.
- Tests combined into existing scenarios: 2.
- Tests relocated: 0. Tests added: 0.
- Net source change: 224 lines removed. No moved lines are counted as deletion.

Other categories from the broader audit remain unreviewed or unimplemented in this tranche. Recheck their current-main state before selecting a follow-up. This report does not change the Slice 06 D7 blocker or its named owners.
