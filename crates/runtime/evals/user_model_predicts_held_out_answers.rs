//! Validate held-out dataset mechanics using synthetic records.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use jiff::Timestamp;
use serde::Deserialize;

const MIN_HOLDOUT_ITEMS: usize = 50;

#[derive(Debug, Deserialize)]
struct HoldoutRecord {
    dataset_revision: String,
    record_id: String,
    group_id: String,
    item_id: String,
    timestamp: Timestamp,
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

fn parse_holdout_start(value: &str) -> Result<Timestamp, &'static str> {
    value
        .parse()
        .map_err(|_| "declared holdout boundary must be an RFC 3339 timestamp")
}

fn validate_records(
    records: &[HoldoutRecord],
    holdout_start: &Timestamp,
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
        "USER_MODEL_HELDOUT_MECHANICS candidates={} labelled={} skipped_unlabelled={} labelled_groups={} labelled_items={} minimum_50_labelled_items_met={} source_families={} policy_lineages={} accuracy=NOT_RUN",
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

#[cfg(test)]
mod mechanics_tests;
