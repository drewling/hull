//! Slice 06 M6a held-out dataset mechanics only.
//!
//! The local owner dataset is never checked into the repository. Set
//! `HULL_SLICE06_EVAL_DATASET` to an authorized local `holdout.jsonl` and
//! `HULL_SLICE06_EVAL_HOLDOUT_START` to its frozen RFC 3339 boundary to run
//! structural validation and emit aggregate counts. This checks rows against
//! the declared boundary; it does not select the chronological split or prove
//! D7 acceptance. Production proposal APIs and the accepted labeler call are
//! not available yet, so no accuracy or baseline score is computed.
//!
//! The local-data test is ignored in routine test runs. Invoke it explicitly,
//! and only after the holdout split is frozen, with:
//!
//! ```text
//! HULL_SLICE06_EVAL_DATASET=/path/to/authorized/holdout.jsonl \
//! HULL_SLICE06_EVAL_HOLDOUT_START="${FROZEN_HOLDOUT_START:?set from frozen manifest}" \
//! cargo test -p hull-runtime --test integration -- --ignored --exact user_model_learning::local_owner_holdout_dataset_emits_aggregates_only_when_configured
//! ```

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Deserialize;

const HOLDOUT_START_ENV: &str = "HULL_SLICE06_EVAL_HOLDOUT_START";
const MIN_HOLDOUT_ITEMS: usize = 50;

#[derive(Debug, Deserialize)]
struct HoldoutRecord {
    dataset_revision: String,
    record_id: String,
    group_id: String,
    item_id: String,
    timestamp: DateTime<Utc>,
    source_family: String,
    policy_lineage: String,
    input: String,
    context_tags: Vec<String>,
    allowed_answers: Vec<String>,
    recorded_answer: Option<String>,
    split: String,
    redaction_version: String,
    scan_passed: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Aggregate {
    candidates: usize,
    labelled_records: usize,
    skipped_unlabelled: usize,
    labelled_groups: usize,
    labelled_items: usize,
    source_families: usize,
    policy_lineages: usize,
    minimum_labelled_items_met: bool,
}

fn parse_holdout_start(value: &str) -> Result<DateTime<Utc>, &'static str> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|_| "declared holdout boundary must be an RFC 3339 timestamp")
}

fn validate_records(
    records: &[HoldoutRecord],
    holdout_start: &DateTime<Utc>,
) -> Result<Aggregate, &'static str> {
    if records.is_empty() {
        return Err("dataset has no records");
    }

    let mut record_ids = HashSet::new();
    let mut groups = HashSet::new();
    let mut items = HashSet::new();
    let mut source_families = HashSet::new();
    let mut policy_lineages = HashSet::new();

    for row in records {
        if row.split != "holdout" || row.timestamp < *holdout_start {
            return Err("record is outside the declared temporal holdout");
        }
        if !row.scan_passed {
            return Err("dataset contains a record without a passing privacy scan");
        }
        if row.dataset_revision.is_empty()
            || row.record_id.is_empty()
            || row.group_id.is_empty()
            || row.item_id.is_empty()
            || row.source_family.is_empty()
            || row.policy_lineage.is_empty()
            || row.redaction_version.is_empty()
            || row.input.is_empty()
            || row.allowed_answers.is_empty()
        {
            return Err("dataset record is missing a required field");
        }
        if !record_ids.insert(row.record_id.as_str()) {
            return Err("dataset contains duplicate record identifiers");
        }
        if let Some(answer) = row.recorded_answer.as_ref() {
            if answer.trim().is_empty() {
                return Err("dataset contains an empty label; use null while labeling is pending");
            }
            groups.insert(row.group_id.as_str());
            items.insert(row.item_id.as_str());
            source_families.insert(row.source_family.as_str());
            policy_lineages.insert(row.policy_lineage.as_str());
        }
        // context_tags and all answer/input text are deliberately not emitted.
        let _ = &row.context_tags;
    }

    let labelled_records = records
        .iter()
        .filter(|row| row.recorded_answer.is_some())
        .count();
    Ok(Aggregate {
        candidates: records.len(),
        labelled_records,
        skipped_unlabelled: records.len() - labelled_records,
        labelled_groups: groups.len(),
        labelled_items: items.len(),
        source_families: source_families.len(),
        policy_lineages: policy_lineages.len(),
        minimum_labelled_items_met: items.len() >= MIN_HOLDOUT_ITEMS,
    })
}

fn load_jsonl(path: &Path) -> Result<Vec<HoldoutRecord>, &'static str> {
    if !path.is_file() {
        return Err("configured dataset is not a regular file");
    }
    let file = File::open(path).map_err(|_| "configured dataset could not be opened")?;
    let mut records = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line.map_err(|_| "configured dataset could not be read")?;
        if line.trim().is_empty() {
            return Err("dataset contains a blank line");
        }
        let record = serde_json::from_str(&line)
            .map_err(|_| "dataset row does not match the required schema")?;
        records.push(record);
    }
    Ok(records)
}

fn aggregate_summary(aggregate: &Aggregate) -> String {
    format!(
        "SLICE06_HELDOUT_MECHANICS candidates={} labelled={} skipped_unlabelled={} labelled_groups={} labelled_items={} minimum_50_labelled_items_met={} source_families={} policy_lineages={} accuracy=NOT_RUN",
        aggregate.candidates,
        aggregate.labelled_records,
        aggregate.skipped_unlabelled,
        aggregate.labelled_groups,
        aggregate.labelled_items,
        aggregate.minimum_labelled_items_met,
        aggregate.source_families,
        aggregate.policy_lineages
    )
}

#[test]
#[ignore = "private holdout validation must be explicitly invoked after the split is frozen"]
fn local_owner_holdout_dataset_emits_aggregates_only_when_configured() {
    let Some(path) = std::env::var_os("HULL_SLICE06_EVAL_DATASET") else {
        eprintln!(
            "SKIP: HULL_SLICE06_EVAL_DATASET is unset; local-only held-out evaluation data was not read"
        );
        return;
    };

    let holdout_start = std::env::var(HOLDOUT_START_ENV).unwrap_or_else(|_| {
        panic!("{HOLDOUT_START_ENV} must declare the frozen RFC 3339 holdout boundary")
    });
    let holdout_start = parse_holdout_start(&holdout_start)
        .unwrap_or_else(|reason| panic!("local held-out dataset validation failed: {reason}"));
    let records = load_jsonl(Path::new(&path))
        .unwrap_or_else(|reason| panic!("local held-out dataset validation failed: {reason}"));
    let aggregate = validate_records(&records, &holdout_start)
        .unwrap_or_else(|reason| panic!("local held-out dataset validation failed: {reason}"));
    println!("{}", aggregate_summary(&aggregate));
}

#[cfg(test)]
mod mechanics_tests {
    use super::*;
    use std::io::Write;

    fn synthetic_holdout_start() -> DateTime<Utc> {
        parse_holdout_start("2026-10-20T00:00:00Z").expect("synthetic boundary is valid")
    }

    fn validate_synthetic_records(records: &[HoldoutRecord]) -> Result<Aggregate, &'static str> {
        validate_records(records, &synthetic_holdout_start())
    }

    fn synthetic_record(record_id: String, group_id: String, timestamp: &str) -> HoldoutRecord {
        let item_id = format!("synthetic-item-{record_id}");
        HoldoutRecord {
            dataset_revision: "synthetic-mechanics-only".into(),
            record_id,
            group_id,
            item_id,
            timestamp: DateTime::parse_from_rfc3339(timestamp)
                .unwrap()
                .with_timezone(&Utc),
            source_family: "synthetic-source".into(),
            policy_lineage: "synthetic-policy".into(),
            input: "synthetic fixture, not owner data".into(),
            context_tags: vec!["synthetic".into()],
            allowed_answers: vec!["synthetic-answer".into()],
            recorded_answer: Some("synthetic-answer".into()),
            split: "holdout".into(),
            redaction_version: "synthetic-scan-v1".into(),
            scan_passed: true,
        }
    }

    #[test]
    fn local_jsonl_schema_is_readable_and_parse_errors_are_content_redacted() {
        let valid_file = tempfile::NamedTempFile::new().unwrap();
        let row = serde_json::json!({
            "dataset_revision": "synthetic-mechanics-only",
            "record_id": "synthetic-record",
            "group_id": "synthetic-group",
            "item_id": "synthetic-item",
            "timestamp": "2026-10-20T00:00:00Z",
            "source_family": "synthetic-source",
            "policy_lineage": "synthetic-lineage",
            "input": "synthetic private-looking text",
            "context_tags": ["synthetic"],
            "allowed_answers": ["yes"],
            "recorded_answer": "yes",
            "split": "holdout",
            "redaction_version": "synthetic-v1",
            "scan_passed": true
        });
        serde_json::to_writer(valid_file.as_file(), &row).unwrap();
        let loaded = load_jsonl(valid_file.path()).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].record_id, "synthetic-record");

        let unlabelled_file = tempfile::NamedTempFile::new().unwrap();
        let mut unlabelled = row;
        unlabelled["record_id"] = serde_json::json!("synthetic-unlabelled");
        unlabelled["recorded_answer"] = serde_json::Value::Null;
        serde_json::to_writer(unlabelled_file.as_file(), &unlabelled).unwrap();
        let loaded = load_jsonl(unlabelled_file.path()).unwrap();
        let aggregate = validate_synthetic_records(&loaded).unwrap();
        assert_eq!(aggregate.candidates, 1);
        assert_eq!(aggregate.labelled_records, 0);
        assert_eq!(aggregate.skipped_unlabelled, 1);
        assert!(!aggregate.minimum_labelled_items_met);

        let invalid_file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            invalid_file.as_file(),
            r#"{{"input":"SYNTHETIC_SECRET_MARKER"}}"#
        )
        .unwrap();
        let error = load_jsonl(invalid_file.path()).unwrap_err();
        assert_eq!(error, "dataset row does not match the required schema");
        assert!(!error.contains("SYNTHETIC_SECRET_MARKER"));
    }

    #[test]
    fn validates_records_against_the_declared_boundary_and_rejects_duplicate_ids() {
        let old = synthetic_record("r1".into(), "g1".into(), "2026-10-19T23:59:59Z");
        assert_eq!(
            validate_synthetic_records(&[old]).unwrap_err(),
            "record is outside the declared temporal holdout"
        );

        let at_boundary = synthetic_record(
            "at-boundary".into(),
            "at-boundary-group".into(),
            "2026-10-20T00:00:00Z",
        );
        assert!(validate_synthetic_records(&[at_boundary]).is_ok());

        let duplicate_a = synthetic_record("same".into(), "g1".into(), "2026-10-20T00:00:00Z");
        let duplicate_b = synthetic_record("same".into(), "g2".into(), "2026-10-21T00:00:00Z");
        assert_eq!(
            validate_synthetic_records(&[duplicate_a, duplicate_b]).unwrap_err(),
            "dataset contains duplicate record identifiers"
        );
    }

    #[test]
    fn uses_the_supplied_boundary_instead_of_a_built_in_date() {
        let holdout_start = parse_holdout_start("2026-10-25T12:30:00Z").unwrap();
        let record = synthetic_record(
            "record-at-new-boundary".into(),
            "group-at-new-boundary".into(),
            "2026-10-25T12:30:00Z",
        );

        assert!(validate_records(&[record], &holdout_start).is_ok());
    }

    #[test]
    fn rejects_unscanned_and_mislabelled_rows() {
        let mut unscanned = synthetic_record(
            "record-unscanned".into(),
            "group-unscanned".into(),
            "2026-10-20T00:00:00Z",
        );
        unscanned.scan_passed = false;
        assert_eq!(
            validate_synthetic_records(&[unscanned]).unwrap_err(),
            "dataset contains a record without a passing privacy scan"
        );

        let mut calibration = synthetic_record(
            "record-calibration".into(),
            "group-calibration".into(),
            "2026-10-20T00:00:00Z",
        );
        calibration.split = "calibration".into();
        assert_eq!(
            validate_synthetic_records(&[calibration]).unwrap_err(),
            "record is outside the declared temporal holdout"
        );
    }

    #[test]
    fn reports_fifty_distinct_labelled_items_threshold_without_scoring() {
        let too_few: Vec<_> = (0..49)
            .map(|n| {
                synthetic_record(
                    format!("record-{n}"),
                    format!("group-{n}"),
                    "2026-10-20T00:00:00Z",
                )
            })
            .collect();
        let below_threshold = validate_synthetic_records(&too_few).unwrap();
        assert_eq!(below_threshold.candidates, 49);
        assert_eq!(below_threshold.labelled_records, 49);
        assert_eq!(below_threshold.labelled_items, 49);
        assert!(!below_threshold.minimum_labelled_items_met);

        let enough: Vec<_> = (0..50)
            .map(|n| {
                synthetic_record(
                    format!("record-{n}"),
                    format!("group-{n}"),
                    "2026-10-20T00:00:00Z",
                )
            })
            .collect();
        assert_eq!(
            validate_synthetic_records(&enough).unwrap(),
            Aggregate {
                candidates: 50,
                labelled_records: 50,
                skipped_unlabelled: 0,
                labelled_groups: 50,
                labelled_items: 50,
                source_families: 1,
                policy_lineages: 1,
                minimum_labelled_items_met: true,
            }
        );
    }

    #[test]
    fn pending_labels_do_not_contribute_to_minimum_labelled_item_count() {
        let mut records: Vec<_> = (0..50)
            .map(|n| {
                synthetic_record(
                    format!("record-{n}"),
                    format!("group-{n}"),
                    "2026-10-20T00:00:00Z",
                )
            })
            .collect();
        for record in records.iter_mut().take(2) {
            record.recorded_answer = None;
        }

        let aggregate = validate_synthetic_records(&records).unwrap();
        assert_eq!(aggregate.candidates, 50);
        assert_eq!(aggregate.labelled_records, 48);
        assert_eq!(aggregate.skipped_unlabelled, 2);
        assert_eq!(aggregate.labelled_items, 48);
        assert!(!aggregate.minimum_labelled_items_met);
    }

    #[test]
    fn aggregate_output_contains_only_counts_and_explicit_not_run_status() {
        let record = synthetic_record(
            "SYNTHETIC_RECORD_SECRET".into(),
            "SYNTHETIC_GROUP_SECRET".into(),
            "2026-10-20T00:00:00Z",
        );
        let aggregate = validate_synthetic_records(&[record]).unwrap();
        let output = aggregate_summary(&aggregate);
        assert!(output.contains("candidates=1 labelled=1 skipped_unlabelled=0"));
        assert!(output.contains("accuracy=NOT_RUN"));
        assert!(!output.contains("SYNTHETIC_RECORD_SECRET"));
        assert!(!output.contains("SYNTHETIC_GROUP_SECRET"));
        assert!(!output.contains("synthetic-answer"));
        assert!(!output.contains("synthetic fixture"));
    }

    #[test]
    fn rejects_empty_string_labels_instead_of_treating_them_as_pending() {
        let mut record = synthetic_record(
            "record-empty-label".into(),
            "group-empty-label".into(),
            "2026-10-20T00:00:00Z",
        );
        record.recorded_answer = Some("  ".into());
        assert_eq!(
            validate_synthetic_records(&[record]).unwrap_err(),
            "dataset contains an empty label; use null while labeling is pending"
        );
    }
}
