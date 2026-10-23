# Slice 06 held-out evaluation: QA mechanics

Plan item: `06-user-model/M6b` (supporting test mechanics only; not production M6b acceptance).

## Current evidence boundary

`crates/runtime/tests/user_model_learning.rs` is an opt-in local-dataset **mechanics** harness. It does not call a production user-model Runtime/Store path, predict answers, score accuracy, or implement the still-open labeler decision. The Slice 06 APIs are not present on the source basis inspected for this harness. Synthetic unit fixtures prove only validation mechanics and are never owner-quality evidence.

The authorized dataset is local-only and must not be committed or copied into CI. Set `HULL_SLICE06_EVAL_DATASET` to the explicitly authorized `holdout.jsonl` path to opt in. If unset, the test prints a clear `SKIP` line and does not open any dataset. Do not log the configured path or record contents. The harness emits aggregate counts only and explicitly prints `accuracy=NOT_RUN`. It does not read the researcher's local contract file or discover data paths on its own.

Expected JSONL fields are `dataset_revision`, `record_id`, `group_id`, `item_id`, `timestamp`, `source_family`, `policy_lineage`, `input`, `context_tags`, `allowed_answers`, `recorded_answer`, `split`, `redaction_version`, and `scan_passed`. `recorded_answer` may be null while labeling is pending. The harness validates schema, required values, unique record IDs, `split=holdout`, timestamps at or after `2026-10-20T00:00:00Z`, and the passing redaction-scan marker across candidate rows. Null-label candidates are counted but excluded from labeled group/item/source/policy aggregates; empty-string labels are rejected. The minimum is 50 distinct *labeled* holdout items, reported as a boolean rather than a gate that turns candidate rows into evaluation data. The exact cutoff and fields were supplied by design-researcher on 2026-10-23; they are not claims of a completed 70/30 split or that calibration data has been examined.

Researcher-reported status (not independently observed by QA): the local extraction currently contains 457 holdout candidates, with `recorded_answer` unset pending labeling. These are candidates, not an evaluation set. The labeler-owner decision remains open. The harness must report `accuracy=NOT_RUN` until labels exist and the evaluation protocol is approved.

## Requirement-to-check map

| Requirement | Code check | Evidence meaning / current limitation |
|---|---|---|
| Local-only dataset, CI-safe absent path | `local_owner_holdout_dataset_emits_aggregates_only_when_configured` checks the env var before opening a file and returns with `SKIP` when absent | Proves opt-in mechanics only; run output should be captured without setting the variable to verify the absent case. No owner data is used in ordinary CI. |
| Required row schema | `load_jsonl` deserializes each line and maps failures to generic non-content errors | Malformed schema is rejected without printing input or raw JSON. |
| Temporal holdout separation | `validate_records` rejects non-holdout rows and timestamps earlier than the fixed cutoff | Does not prove the upstream extraction used all source history correctly or enforce the earlier calibration partition. |
| Pending labels / candidate status | JSONL mechanics fixture uses `recorded_answer=null`; `validate_records` counts it as a candidate and skips it from labeled aggregates | The harness does not treat unlabeled candidates as evaluated examples; the researcher-reported 457 candidates have not been inspected by QA. |
| Grouping and minimum labeled holdout size | `validate_records` counts distinct group IDs and items among labeled rows and exposes `minimum_labelled_items_met` | Synthetic mechanics checks 49 labeled items => false, 50 => true, and 48 labeled + 2 null among 50 candidates => false. This is a threshold indicator only, not an accuracy result or an error on candidate extraction. It does not prove lineage disjointness against a calibration set. |
| Scan/redaction precondition | Each row must have `scan_passed=true` and a redaction version | Trusts the researcher's scan marker; does not independently inspect personal records or validate the scan implementation. |
| Aggregate-only output | The integration entrypoint emits candidate/labeled/skipped counts, labeled groups/items/source families/policy lineages, threshold boolean, and `accuracy=NOT_RUN` | No prompt, record ID, input, answer, context tag, dataset path, or per-example metric is output. |
| Production evaluation and baselines | Not implemented | Blocked until M3 evaluation/proposal APIs and main-lead's labeler decision; no-model and preference-list baselines, quality metrics, calibration, confidence/coverage, and uncertainty remain unmeasured. |

## Run procedure

Normal CI invocation:

```sh
cargo test --locked -p hull-runtime --test user_model_learning -- --nocapture
```

Expected absent-data output contains `SKIP: HULL_SLICE06_EVAL_DATASET is unset`; no private file should be opened. An authorized local run may set the variable to the approved holdout path, capture only the aggregate line, and keep the path and data local. Null labels remain skipped; do not report a metric until there are at least 50 distinct labeled holdout items and the evaluation protocol is approved. Do not add the dataset path or records to command logs, CI configuration, PR text, screenshots, or repository artifacts.

These checks are a staging harness, not Slice 06 acceptance. M6a remains open until the owner-approved labeler and production proposal API are present, the pinned temporal split is independently verified, at least 50 distinct labeled holdout items are available, and aggregate-only production evaluation compares the required baselines. The harness file is listed among M6b QA artifacts, but this mechanics-only test does not provide M6b real Runtime+SQLite acceptance; M6c remains native walkthrough/footprint evidence.
