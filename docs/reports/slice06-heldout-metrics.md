# Slice 06 held-out metrics (M6b), aggregate only

Plan item: `06-user-model/M6b`. Mechanics and counts only. No record text, answers or item content is in this file.

## Status
**INSUFFICIENT_HOLDOUT.** The rubric requires at least 50 independently scorable decision lineages in the holdout after deduplication. The holdout has no lineage key yet, and it has no label. No accuracy claim is made. No model, baseline or metric has been run.

## Run
- Extractor: `docs/scripts/slice06-extract` at `3dab038` (branch `research/slice06-extractor`, PR 257).
- Dataset revision: `s06-2026-10-23-v1`. Holdout start: `2026-10-20T00:00:00Z`.
- Output: local proof dir only, outside the repository (0700 dir, 0600 files). Not in Git.
- Counts are a live snapshot of the owner log and session folder. The owner log grew during this work, so counts can differ from other runs.

## Counts

| Measure | Train | Holdout | Total |
|---|---|---|---|
| Rows (records) | 666 | 396 | 1062 |
| Share of rows | 62.7% | 37.3% | 100% |
| Rows with a candidate `recorded_answer` | 14 | 174 | 188 |
| Rows with no candidate (`recorded_answer` null) | 652 | 222 | 874 |
| Distinct `item_id` (decision proxy) | 513 | 322 | 829 |
| Rows that passed the secret scan | 666 | 396 | 1062 |
| Rows with `allowed_answers` populated | 0 | 0 | 0 |

By source family: train has 20 owner-log and 646 session rows. Holdout has 236 owner-log and 160 session rows.

Source-level: 421 session files had a role-field check pass, 42 session files were dropped whole for a secret pattern, and 0 records were dropped for secrets at record level.

## Answer to the bar
- Usable holdout size against the 50-lineage minimum: **not met.** The extractor has no lineage key, so the rubric's count cannot be stated exactly. The best proxy is 322 distinct decision IDs, and only 174 of those have a candidate answer. Neither figure is a labelled set.
- The candidate pairs are not labels. `allowed_answers` is empty on every row, so no answer set has been frozen. No item has an owner-approved label.
- Labelling has not started. It is blocked on the rubric approval and the 60-minute pairing window decision.

## Leakage finding
- Six item IDs appear in both train and holdout. This is a blocking finding under the rubric's leakage rule.
- All 58 affected holdout rows are session rows with no candidate answer. None of the 174 candidate pairs is affected.
- Fix needed before any evaluation: assign item and lineage groups to one split only, then re-run the split.

## Per-label counts
Not available. No label exists. Per-label counts are `NOT_MEASURED`.

## Metrics
Exact agreement, accepted-equivalent agreement, answered-only agreement, coverage, correction rate, policy violations, calibration and segments are all `NOT_MEASURED`. No system has been run.

## Limits
- The extractor groups owner-log rows by calendar date, not by decision. The rubric's lineage count needs a separate definition before it can be applied.
- The 60-minute pairing window is a provisional choice, flagged REVISIT for the lead.
- Client-term stripping was not applied. No client-term file was loaded.
- Cargo was not run. This is a docs-only report.

## Next
1. The lead sets the lineage definition and confirms the 60-minute window.
2. Fix the six shared item IDs, then re-run the extractor and the split check.
3. Label under the frozen rubric, then count lineages against the 50 minimum.
