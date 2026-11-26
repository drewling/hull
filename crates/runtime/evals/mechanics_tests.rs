use super::*;
use std::io::Write;

fn synthetic_holdout_start() -> Timestamp {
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
        timestamp: timestamp.parse().unwrap(),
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
