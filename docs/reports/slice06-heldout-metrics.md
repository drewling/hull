# Slice 06 held-out metrics (M6b), aggregate only

Plan item: `06-user-model/M6b`. Mechanics and counts only. No record text, answers or item content is in this file.

## Status
**Bar not yet met on labels.** The holdout has 54 decision lineages, which clears the rubric's 50 minimum on lineage count. Only 7 of those lineages carry a label, and those labels are keyword buckets, not owner-approved. Labels are not an evaluation set. No accuracy claim is made. No model, baseline or metric has run.

## Run
- Extractor: `docs/scripts/slice06-extract` with the lineage change (branch `docs/slice06-lineage-labels`, not yet merged). Built on the 257 extractor tip `3dab038`.
- Dataset revision: `s06-2026-10-23-v1`. Holdout start: `2026-10-20T00:00:00Z`.
- Output: local proof dir only, outside the repository (0700 dir, 0600 files). Not in Git.
- Counts are a live snapshot of the owner log and session folder. The owner log grows, so counts can differ between runs.

## Lineage key and split
- Session rows: the session file id.
- Owner-log rows: the calendar date plus the first referenced slice, PR or milestone token in the entry. Entries with no such token fall back to the date alone.
- The split is by lineage, using the lineage's earliest timestamp. Every row of a lineage lands in one split.

## Counts

| Measure | Train | Holdout | Total |
|---|---|---|---|
| Rows | 666 | 416 | 1082 |
| Distinct lineages | 268 | 54 | 322 |
| Lineages carrying a label | 1 | 7 | 8 |
| Rows with a candidate `recorded_answer` | 14 | 174 | 188 |
| Owner-log rows | 20 | 236 | 256 |
| Session rows | 646 | 180 | 826 |

Labels (keyword bucket, count of rows):
- Train: reject 7, redirect 1.
- Holdout: reject 56, approve 11, redirect 5, ask-more 18.

Session-level: 421 session files had a role-field check pass. 43 session files were dropped whole for a secret pattern. No record was dropped for a secret at record level.

## Against the rubric bar
- Lineage count: 54 holdout lineages against a minimum of 50. Met on count only.
- Labelled lineages: 7 holdout lineages carry a label, far below the 50 that an evaluation would need. This is the real gap.
- The labels come from fixed keyword rules applied to the owner's next recorded reply. They are mechanical and they are not reviewed. The rubric's 10 percent second pass has not been run.

## Leakage
- Lineage crossing between splits: 0. Each lineage sits in one split.
- Item IDs in both splits: 6. These are session rows whose user text repeats across different sessions. All 58 affected holdout rows are session rows with no candidate answer, and they sit in 27 holdout lineages. The rubric's dedup rule covers this case. The lead needs to set how repeated text is handled before any evaluation.

## Per-label counts
Holdout labels are listed above. They are keyword buckets, not owner-approved, and they are not used for any metric yet.

## Metrics
Exact agreement, accepted-equivalent agreement, answered-only agreement, coverage, correction rate, policy violations, calibration and segments are all `NOT_MEASURED`. No system has been run.

## Limits
- The owner-log lineage key is weak. Only 17 of 256 owner entries carry a slice, PR or milestone token, so most owner rows fall back to the date.
- The keyword buckets are a first pass. They are not checked against the owner's intent.
- The 60-minute pairing window is a provisional choice, flagged REVISIT for the lead.
- Client-term stripping was not applied. No client-term file was loaded.
- Cargo was not run. This is a docs-only report.

## Next
1. The lead decides the repeated-text dedup rule and confirms the 60-minute window.
2. Run the 10 percent second labelling pass on the holdout and report agreement.
3. Label beyond the 7 holdout lineages, or report the shortfall as the blocker.
