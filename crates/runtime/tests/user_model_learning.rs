#![allow(dead_code, unused_imports)]
//! Slice 06 M6a held-out dataset mechanics only.
//!
//! The local owner dataset is never checked into the repository. Set
//! `HULL_SLICE06_EVAL_DATASET` to an authorized local `holdout.jsonl` to run
//! structural validation and emit aggregate counts. This is not a user-model
//! evaluator: production proposal APIs and the accepted labeler call are not
//! available yet, so no accuracy or baseline score is computed.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Deserialize;

const HOLDOUT_START: &str = "2026-10-20T00:00:00Z";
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

fn validate_records(records: &[HoldoutRecord]) -> Result<Aggregate, &'static str> {
    if records.is_empty() {
        return Err("dataset has no records");
    }

    let cutoff = DateTime::parse_from_rfc3339(HOLDOUT_START)
        .expect("fixed cutoff is valid")
        .with_timezone(&Utc);
    let mut record_ids = HashSet::new();
    let mut groups = HashSet::new();
    let mut items = HashSet::new();
    let mut source_families = HashSet::new();
    let mut policy_lineages = HashSet::new();

    for row in records {
        if row.split != "holdout" || row.timestamp < cutoff {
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





#[cfg(test)]
mod mechanics_tests {
    use super::*;
    use std::io::Write;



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
        let aggregate = validate_records(&loaded).unwrap();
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












}
