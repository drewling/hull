# Slice 06 held-out metrics (M6b), aggregate only

Plan item: `06-user-model/M6b`. Mechanics and counts only. No record text, answers or item content is in this file.

## Status
**NOT_MEASURED.** The data run has not happened yet. This file fixes the pass criteria before any number is written.

## Pass criteria (D8, accepted 2026-10-22)
Auto-answer stays off by default. It may be enabled for one scope only if all three hold on the holdout:
1. The model is right on at least 95 percent of at-or-above-threshold items.
2. The model beats both baselines.
3. The owner turns it on.

Hard boundaries are never auto-answered. Manual suggestions say Unevaluated until then.

The rubric bar for independently scorable decision lineages is 50. It is not lowered.

## Run
- Extractor: `docs/scripts/slice06-extract`, branch `feat/slice06-source-sessions` (head `7ad2318`, after the relay and reminder fixes). It reads jcode jsonl sessions, jcode snapshots (`session_*.json`) and Claude project logs. Session files with a secret are dropped whole.
- Dataset revision: `s06-2026-10-23-v1`. Holdout start: `2026-10-20T00:00:00Z`.
- Output: local proof dir only, outside the repository (0700 dir, 0600 files). Not in Git.
- Counts are a live snapshot. The sources grow, so counts can differ between runs.

## Scoring rule
- A candidate is one typed user turn that directly follows an assistant proposal or question. Typed means the turn is not a tool result, seat relay, system reminder, scheduled or ambient task, or system or background display row.
- Rows with no candidate are `excluded`. They are counted and not scored, and their text is not written to any training file.
- Labels come from the written rubric (approve, reject, redirect, ask-more) applied by a classifier, with a second model checking about 10 percent of rows. Agreement is reported as measured.

## Counts
Not yet measured.

## Metrics
Exact agreement, accepted-equivalent agreement, answered-only agreement, coverage, correction rate, policy violations, calibration and segments are all `NOT_MEASURED`. No system has been run.

## Limits
- The 60-minute pairing window from the earlier run is provisional, flagged REVISIT for the lead.
- Client-term stripping needs a local term file. None is loaded in this pass.
- Cargo was not run. This is a docs-only report.
