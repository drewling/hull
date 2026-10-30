//! Provider-free recorded usage pages, with explicit limits of historical accounting.

use super::{CliCommand, CliError, Runtime, json_error, parse_id};
use hull_core::{ProjectId, SeatId};
use serde_json::{Value, json};
use std::fmt::Write as _;

const DISCLOSURE: &str = "Recorded reports only, not complete per-turn accounting. Older versions saved omitted cache counts as zero, so legacy zero values cannot be distinguished from provider-reported zero; seat totals may include these ambiguous legacy values. Cost estimates treat omitted cache counters as zero, while usage displays still say Not reported. Input counter semantics differ by provider. Recorded cost is an API-equivalent estimate, not an invoice or subscription charge. No cache hit rate or savings inferred. Empty reports do not mean zero usage. Local bootstrap may create project identity/metadata, but creates no work and contacts no provider.";

pub(super) fn parse(seat: &str, args: &[&str]) -> Result<CliCommand, CliError> {
    let mut limit = None;
    let mut after = None;
    for pair in args.chunks(2) {
        let [option, value] = pair else {
            return Err(CliError("usage options require a value".into()));
        };
        match *option {
            "--limit" if limit.is_none() => {
                limit = Some(
                    value
                        .parse::<usize>()
                        .ok()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or_else(|| {
                            CliError("usage --limit must be between 1 and 100".into())
                        })?,
                );
            }
            "--after" if after.is_none() => {
                after = Some(
                    serde_json::from_str(value)
                        .map_err(|_| CliError("invalid usage continuation JSON".into()))?,
                );
            }
            _ => {
                return Err(CliError(
                    "usage accepts --limit N and --after CURSOR_JSON once each".into(),
                ));
            }
        }
    }
    Ok(CliCommand::SeatUsage {
        seat: seat.into(),
        limit: limit.unwrap_or(50),
        after,
    })
}

pub(super) async fn inspect(
    runtime: &Runtime,
    project: ProjectId,
    seat: &str,
    limit: usize,
    after: Option<hull_store::SeatUsageCursor>,
) -> Result<Value, CliError> {
    let seat = parse_id::<SeatId>(seat, "seat")?;
    let page = runtime.seat_usage_page(project, seat, after, limit).await?;
    let mut text = format!(
        "Recorded usage for seat {seat}\n{DISCLOSURE}\nProject revision: {}\n",
        page.revision
    );
    let cache_read = page
        .summary
        .tokens
        .as_ref()
        .and_then(|tokens| tokens.cache_read);
    let cache_write = page
        .summary
        .tokens
        .as_ref()
        .and_then(|tokens| tokens.cache_write);
    let _ = writeln!(
        text,
        "\nSeat cache totals across recorded reports:\nCache read: {}\nCache write: {}",
        cache_count_label(cache_read),
        cache_count_label(cache_write),
    );
    for record in &page.records {
        let cache_read = record.tokens.as_ref().and_then(|tokens| tokens.cache_read);
        let cache_write = record.tokens.as_ref().and_then(|tokens| tokens.cache_write);
        let _ = writeln!(
            text,
            "\nProvider: {} | Model: {} | Catalog: {}\nRun: {} | Attempt: {} | Report: {}\nStatus: {:?}\nRecorded tokens: {}\nCache read: {}\nCache write: {}\nRecorded estimated cost: {}",
            record.route.provider,
            record.route.model,
            record
                .route
                .price_catalog_revision
                .as_deref()
                .unwrap_or("unknown"),
            record.run,
            record.attempt,
            record.report_key,
            record.status,
            serde_json::to_string(&record.tokens).map_err(json_error)?,
            cache_count_label(cache_read),
            cache_count_label(cache_write),
            serde_json::to_string(&record.cost).map_err(json_error)?,
        );
    }
    if page.records.is_empty() {
        text.push_str("No recorded usage reports on this page.\n");
    }
    if let Some(cursor) = &page.next_cursor {
        let _ = writeln!(
            text,
            "\nMore records. Continue with --after '{}'",
            serde_json::to_string(cursor)
                .map_err(json_error)?
                .replace('\'', "'\\''")
        );
    } else {
        text.push_str("\nEnd of recorded reports at this revision.\n");
    }
    Ok(json!({
        "operation": "seat_usage", "page": page,
        "historical_cache_field_presence": "unknown",
        "per_turn_completeness": "unknown",
        "cost_provenance": "recorded_api_equivalent_estimate_not_invoice",
        "disclosure": DISCLOSURE, "answer": text,
    }))
}

fn cache_count_label(count: Option<u64>) -> String {
    count.map_or_else(|| "Not reported".into(), |count| format!("{count} tokens"))
}
