# Slice 06 held-out metrics (M6b), aggregate only

Plan item: `06-user-model/M6b`. Mechanics and counts only. No record text, answers or item content is in this file.

## Status
**INSUFFICIENT.** The scored holdout has 10 candidate lineages with 174 rows, and 7 of those lineages carry a label. The rubric requires at least 50 independently scorable decision lineages. The bar is not met, and this stands. No accuracy claim is made. No model, baseline or metric has run.

## Run
- Extractor: `docs/scripts/slice06-extract` with the widened source, on branch `feat/slice06-widen-source` (PR 273, head `226b41c`), built on current `origin/main`. The first run used PR 271 at `c7d1a8c`, which predates the widening.
- Dataset revision: `s06-2026-10-23-v1`. Holdout start: `2026-10-20T00:00:00Z`.
- Output: local proof dir only, outside the repository (0700 dir, 0600 files). Not in Git.
- Counts are a live snapshot of the owner log and session folder. The owner log grows, so counts can differ between runs.

## Lineage key and split
- Session rows: the session file id.
- Owner-log rows: the calendar date plus the first referenced slice, PR or milestone token. Entries with no such token fall back to the date alone.
- The split is by lineage, using the lineage's earliest timestamp. Every row of a lineage lands in one split.

## Scoring rule
- Rows with no candidate answer are `excluded`. They are counted and not scored. Their text is not written to any training file.
- Candidate answers are the owner's next recorded reply, with the date prefix and speaker tag removed. The widened source also takes session user turns that directly follow an assistant message ending in a question. Owner-log decision lines and advisor relays were already in the owner-log source.

## Counts

The table below is the first run, before widening. The widened run is in the last section.

| Measure | Train | Holdout |
|---|---|---|
| Candidate rows | 14 | 174 |
| Candidate lineages | 1 | 10 |
| Labelled candidate lineages | 1 | 7 |
| Excluded rows (no candidate) | | 898 across both splits |

Records total 1086, which is 14 train plus 174 holdout plus 898 excluded. An earlier snapshot showed 894 excluded because the owner log has grown since.

Labels, rule 1 (keyword rule, all candidate rows): reject 63, redirect 6, approve 11, ask-more 18. 90 candidate rows are unlabelled.

## Second pass
- Rule 2 (opening-word rule) labels 16 candidate rows: approve 5, ask-more 8, reject 3.
- 15 rows are labelled by both rules. They agree on 10 and disagree on 5, which is 67 percent agreement.
- The rubric asks for every 10th labelled item. The labelled set is too small for a 10 percent sample to be meaningful, so this agreement is reported only as a rough check.

## Against the rubric bar
- Scorable lineages: 7 labelled holdout lineages. The bar is 50. Not met.
- The labels are keyword rules applied to the owner's next reply. They are not owner-approved.

## Leakage
- Lineages crossing splits: 0.
- Item IDs repeated across splits were found in an earlier run as repeated session text. The lead has set that rows with no candidate are excluded, so the repeated text in those rows does not reach scoring or training.

## Metrics
Exact agreement, accepted-equivalent agreement, answered-only agreement, coverage, correction rate, policy violations, calibration and segments are all `NOT_MEASURED`. No system has been run.

## Limits
- The owner-log lineage key is weak. Most owner rows fall back to the date.
- The keyword and opening-word rules are first-pass rules, and the second rule set covers little of the data.
- The 60-minute pairing window is provisional, flagged REVISIT for the lead.
- Client-term stripping was not applied. No client-term file was loaded.
- Cargo was not run. This is a docs-only report.

## Next
1. The lead confirms the 60-minute pairing window and the labelling rules.
2. Label the unlabelled candidates under an agreed rule, or report them as unlabelable.
3. Grow the holdout past the 50-lineage bar, or report INSUFFICIENT as the result.

## Widened source rerun (INSUFFICIENT stands)
- Source added: session user turns that directly follow an assistant message ending in a question. Owner-log decision lines and advisor relays were already in the owner-log source.
- Records total 1104: train 16, holdout 174, excluded 914. Lineages total 325: holdout 57, train 268 (lineage counts include candidate-less lineages).
- Session answers are thin: 2 in train, 0 in holdout. Across 6,909 assistant messages only 39 contain a question mark.
- Scored holdout: 174 candidate rows in 10 candidate lineages, 7 labelled. Bar of 50 not met. Result **INSUFFICIENT**.
- Rule 1 labels 100 candidate rows overall. Rule 2 audit labels 16. Agreement on the 15 rows both label is 10 of 15 (67 percent), reported as low with no tuning to raise it.
