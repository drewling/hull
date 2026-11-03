//! Provider-free recorded usage pages, with explicit limits of historical accounting.

use super::{CliCommand, CliError, Runtime, json_error, parse_id};
use hull_core::{ProjectId, SeatId, TokenUsage, UsageRecord};
use hull_providers::{PRICE_CATALOG_REVISION, calculate_cache_read_savings};
use serde_json::{Value, json};
use std::fmt::Write as _;

const DISCLOSURE: &str = "Recorded reports only, not complete per-turn accounting. Older versions saved omitted cache counts as zero, so legacy zero values cannot be distinguished from provider-reported zero; those reports are excluded from cache metrics. Recorded cost estimates may treat omitted cache counters as zero; cache metrics require reported counters. Input counter semantics differ by provider. Cache-read savings use the current price catalog and are API-equivalent estimates, not invoice or subscription charges. Empty reports do not mean zero usage. Local bootstrap may create project identity/metadata, but creates no work and contacts no provider.";

#[derive(Debug, Default, PartialEq, Eq)]
struct CacheMetrics {
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    hit_rate_basis_points: Option<u64>,
    estimated_savings_micros: Option<u64>,
    has_legacy_ambiguity: bool,
}

struct CacheMetricsAccumulator {
    has_records: bool,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    hit_rate_denominator: u128,
    hit_rate_complete: bool,
    estimated_savings_micros: Option<u64>,
    has_legacy_ambiguity: bool,
}

impl Default for CacheMetricsAccumulator {
    fn default() -> Self {
        Self {
            has_records: false,
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            hit_rate_denominator: 0,
            hit_rate_complete: true,
            estimated_savings_micros: Some(0),
            has_legacy_ambiguity: false,
        }
    }
}

impl CacheMetricsAccumulator {
    fn add(&mut self, record: &UsageRecord) {
        self.has_records = true;
        let has_legacy_ambiguity = record.route.price_catalog_revision.is_none();
        self.has_legacy_ambiguity |= has_legacy_ambiguity;
        self.cache_read_tokens =
            add_reported_cache(self.cache_read_tokens, record, |tokens| tokens.cache_read);
        self.cache_write_tokens =
            add_reported_cache(self.cache_write_tokens, record, |tokens| tokens.cache_write);

        let cache_counts = record
            .tokens
            .and_then(|tokens| Some((tokens, tokens.cache_read?, tokens.cache_write?)));
        let Some((tokens, cache_read, cache_write)) =
            cache_counts.filter(|_| !has_legacy_ambiguity)
        else {
            self.hit_rate_complete = false;
            self.estimated_savings_micros = None;
            return;
        };
        let uncached_input = match record.route.provider.as_str() {
            "anthropic" => Some(tokens.input),
            "openai" => cache_read
                .checked_add(cache_write)
                .and_then(|cached| tokens.input.checked_sub(cached)),
            _ => None,
        };
        let Some(uncached_input) = uncached_input else {
            self.hit_rate_complete = false;
            self.estimated_savings_micros = None;
            return;
        };
        let Some(denominator) = self
            .hit_rate_denominator
            .checked_add(u128::from(cache_read))
            .and_then(|total| total.checked_add(u128::from(cache_write)))
            .and_then(|total| total.checked_add(u128::from(uncached_input)))
        else {
            self.hit_rate_complete = false;
            self.estimated_savings_micros = None;
            return;
        };
        self.hit_rate_denominator = denominator;

        self.estimated_savings_micros = self.estimated_savings_micros.and_then(|total| {
            if record.route.price_catalog_revision.as_deref() != Some(PRICE_CATALOG_REVISION) {
                return None;
            }
            let savings =
                calculate_cache_read_savings(&record.route.provider, &record.route.model, &tokens)?;
            total.checked_add(savings.micros)
        });
    }

    fn finish(self) -> CacheMetrics {
        if !self.has_records {
            return CacheMetrics::default();
        }
        let hit_rate_basis_points = if self.hit_rate_complete && self.hit_rate_denominator > 0 {
            self.cache_read_tokens.and_then(|read| {
                u128::from(read)
                    .checked_mul(10_000)?
                    .checked_add(self.hit_rate_denominator / 2)?
                    .checked_div(self.hit_rate_denominator)
                    .and_then(|value| u64::try_from(value).ok())
            })
        } else {
            None
        };
        CacheMetrics {
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            hit_rate_basis_points,
            estimated_savings_micros: self.estimated_savings_micros,
            has_legacy_ambiguity: self.has_legacy_ambiguity,
        }
    }
}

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
    let mut page = runtime
        .seat_usage_page(project, seat, after.clone(), limit)
        .await?;
    let metrics = collect_cache_metrics(runtime, project, seat, page.revision).await?;
    if let Some(tokens) = page.summary.tokens.as_mut() {
        tokens.cache_read = metrics.cache_read_tokens;
        tokens.cache_write = metrics.cache_write_tokens;
    }
    for record in &mut page.records {
        redact_legacy_cache_counts(record);
    }
    if let Some(record) = page.latest_completed.as_mut() {
        redact_legacy_cache_counts(record);
    }
    let mut text = format!(
        "Recorded usage for seat {seat}\n{DISCLOSURE}\nProject revision: {}\n",
        page.revision
    );
    let _ = writeln!(
        text,
        "\nSeat cache metrics across recorded reports:\nCache read: {}\nCache write: {}\nCache hit rate: {}\nTokens saved: {}",
        cache_count_label(metrics.cache_read_tokens),
        cache_count_label(metrics.cache_write_tokens),
        hit_rate_label(metrics.hit_rate_basis_points),
        cache_count_label(metrics.cache_read_tokens),
    );
    match metrics.estimated_savings_micros {
        Some(micros) => {
            let _ = writeln!(text, "Estimated money saved from cache reads: {}", usd_label(micros));
        }
        None => text.push_str(
            "Cost not shown: there are no recorded reports, cache counters are incomplete or ambiguous, or existing pricing does not cover every report.\n",
        ),
    }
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
        "cache_metrics": {
            "hit_rate_basis_points": metrics.hit_rate_basis_points,
            "tokens_saved": metrics.cache_read_tokens,
            "estimated_savings_micros": metrics.estimated_savings_micros,
            "currency": metrics.estimated_savings_micros.map(|_| "USD"),
            "legacy_ambiguity": metrics.has_legacy_ambiguity,
        },
        "historical_cache_field_presence": "unknown",
        "per_turn_completeness": "unknown",
        "cost_provenance": "recorded_api_equivalent_estimate_not_invoice",
        "disclosure": DISCLOSURE, "answer": text,
    }))
}

async fn collect_cache_metrics(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    revision: i64,
) -> Result<CacheMetrics, CliError> {
    let mut metrics = CacheMetricsAccumulator::default();
    let mut cursor = None;
    loop {
        let history_page = runtime.seat_usage_page(project, seat, cursor, 100).await?;
        if history_page.revision != revision {
            return Err(CliError(
                "usage history changed while collecting cache metrics; retry the command".into(),
            ));
        }
        for record in &history_page.records {
            metrics.add(record);
        }
        cursor = history_page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    Ok(metrics.finish())
}

fn cache_count_label(count: Option<u64>) -> String {
    count.map_or_else(|| "Not reported".into(), |count| format!("{count} tokens"))
}

fn hit_rate_label(basis_points: Option<u64>) -> String {
    basis_points.map_or_else(
        || "Not reported".into(),
        |basis_points| format!("{}.{:02}%", basis_points / 100, basis_points % 100),
    )
}

fn usd_label(micros: u64) -> String {
    format!("${}.{:06} USD", micros / 1_000_000, micros % 1_000_000)
}

fn redact_legacy_cache_counts(record: &mut UsageRecord) {
    if record.route.price_catalog_revision.is_none()
        && let Some(tokens) = record.tokens.as_mut()
    {
        tokens.cache_read = None;
        tokens.cache_write = None;
        tokens.cache_write_details = None;
    }
}

#[cfg(test)]
fn cache_metrics(records: &[UsageRecord]) -> CacheMetrics {
    let mut metrics = CacheMetricsAccumulator::default();
    for record in records {
        metrics.add(record);
    }
    metrics.finish()
}

fn add_reported_cache(
    total: Option<u64>,
    record: &UsageRecord,
    select: impl Fn(TokenUsage) -> Option<u64>,
) -> Option<u64> {
    record.route.price_catalog_revision.as_ref()?;
    total?.checked_add(select(record.tokens?)?)
}

#[cfg(test)]
mod tests {
    use super::cache_metrics;
    use hull_core::{
        AttemptId, ProjectId, RunId, Scope, SeatId, TerminalReason, TokenUsage, UsageRecord,
        UsageRoute, UsageStatus,
    };
    use hull_providers::PRICE_CATALOG_REVISION;

    fn report(
        provider: &str,
        model: &str,
        revision: Option<&str>,
        tokens: TokenUsage,
    ) -> UsageRecord {
        let project = ProjectId::new();
        UsageRecord {
            report_key: "report".into(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            scope: Scope::new(project, None, None).unwrap(),
            seat: SeatId::new(),
            route: UsageRoute {
                provider: provider.into(),
                model: model.into(),
                price_catalog_revision: revision.map(str::to_owned),
            },
            tokens: Some(tokens),
            cost: None,
            status: UsageStatus::ProviderReported,
            terminal_reason: TerminalReason::Completed,
        }
    }

    fn usage(input: u64, cache_read: Option<u64>, cache_write: Option<u64>) -> TokenUsage {
        TokenUsage {
            input,
            output: 0,
            cache_read,
            cache_write,
            cache_write_details: None,
        }
    }

    #[test]
    fn per_seat_hit_rate_uses_each_providers_uncached_input_semantics() {
        let records = [
            report(
                "anthropic",
                "claude-sonnet-5-5",
                Some(PRICE_CATALOG_REVISION),
                usage(10, Some(10), Some(10)),
            ),
            report(
                "openai",
                "gpt-6.1-sol",
                Some(PRICE_CATALOG_REVISION),
                usage(30, Some(10), Some(10)),
            ),
        ];

        let metrics = cache_metrics(&records);
        assert_eq!(
            (
                metrics.cache_read_tokens,
                metrics.cache_write_tokens,
                metrics.hit_rate_basis_points,
                metrics.estimated_savings_micros,
                metrics.has_legacy_ambiguity,
            ),
            (Some(20), Some(20), Some(3_333), Some(38), false)
        );
    }

    #[test]
    fn cache_savings_require_both_reported_cache_counters() {
        let incomplete = report(
            "openai",
            "gpt-6.1-sol",
            Some(PRICE_CATALOG_REVISION),
            usage(100, Some(50), None),
        );
        let complete = report(
            "openai",
            "gpt-6.1-sol",
            Some(PRICE_CATALOG_REVISION),
            usage(100, Some(50), Some(0)),
        );

        assert_eq!(cache_metrics(&[incomplete]).estimated_savings_micros, None);
        assert!(
            cache_metrics(&[complete])
                .estimated_savings_micros
                .is_some()
        );
    }
}
