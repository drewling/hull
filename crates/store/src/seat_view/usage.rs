use crate::{StoreError, Transaction, UsageRecord, UsageStatus, params};
use hull_core::{
    AttemptId, CacheWriteDetails, CostAmount, ProjectId, RunId, SeatId, SeatUsage, TerminalReason,
    TokenUsage, UsageCoverage,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct UsageAccumulator {
    attempts_with_usage: BTreeSet<(RunId, AttemptId)>,
    token_total: TokenUsage,
    total_tokens: u64,
    total_tokens_known: bool,
    costs_by_currency: BTreeMap<String, u64>,
    catalog_revisions: BTreeSet<String>,
    token_complete: bool,
    cost_complete: bool,
    status: UsageStatus,
    token_record_count: usize,
    cache_completeness: CacheUsageCompleteness,
    cache_write_details: Option<CacheWriteDetails>,
}

struct CacheUsageCompleteness {
    read: bool,
    write: bool,
    write_details: bool,
}

impl UsageAccumulator {
    pub(crate) fn new() -> Self {
        Self {
            attempts_with_usage: BTreeSet::new(),
            token_total: TokenUsage::default(),
            total_tokens: 0,
            total_tokens_known: true,
            costs_by_currency: BTreeMap::new(),
            catalog_revisions: BTreeSet::new(),
            token_complete: true,
            cost_complete: true,
            status: UsageStatus::ProviderReported,
            token_record_count: 0,
            cache_completeness: CacheUsageCompleteness {
                read: true,
                write: true,
                write_details: true,
            },
            cache_write_details: None,
        }
    }

    pub(crate) fn add_record(&mut self, record: &UsageRecord) -> Result<(), StoreError> {
        self.attempts_with_usage
            .insert((record.run, record.attempt));
        self.status = match (self.status, record.status) {
            (UsageStatus::Unknown, _) | (_, UsageStatus::Unknown) => UsageStatus::Unknown,
            (UsageStatus::Estimated, _) | (_, UsageStatus::Estimated) => UsageStatus::Estimated,
            _ => UsageStatus::ProviderReported,
        };
        if let Some(tokens) = record.tokens {
            let total_input = total_input_tokens_for_record(record, tokens)?;
            if let Some(input) = total_input {
                let total = input
                    .checked_add(tokens.output)
                    .ok_or(StoreError::MalformedRecord)?;
                self.total_tokens = self
                    .total_tokens
                    .checked_add(total)
                    .ok_or(StoreError::MalformedRecord)?;
            } else {
                self.total_tokens_known = false;
            }
            self.token_total.input = self
                .token_total
                .input
                .checked_add(tokens.input)
                .ok_or(StoreError::MalformedRecord)?;
            self.token_total.output = self
                .token_total
                .output
                .checked_add(tokens.output)
                .ok_or(StoreError::MalformedRecord)?;
            if let Some(cache_read) = tokens.cache_read {
                let total = self.token_total.cache_read.unwrap_or_default();
                self.token_total.cache_read = Some(
                    total
                        .checked_add(cache_read)
                        .ok_or(StoreError::MalformedRecord)?,
                );
            } else {
                self.cache_completeness.read = false;
            }
            if let Some(cache_write) = tokens.cache_write {
                let total = self.token_total.cache_write.unwrap_or_default();
                self.token_total.cache_write = Some(
                    total
                        .checked_add(cache_write)
                        .ok_or(StoreError::MalformedRecord)?,
                );
            } else {
                self.cache_completeness.write = false;
            }
            self.token_record_count += 1;
            self.cache_write_details = match (self.cache_write_details, tokens.cache_write_details)
            {
                (None, Some(details)) if self.cache_completeness.write_details => Some(details),
                (Some(current), Some(details)) if self.cache_completeness.write_details => {
                    if let Some(total) = add_cache_write_details(current, details)? {
                        Some(total)
                    } else {
                        self.cache_completeness.write_details = false;
                        None
                    }
                }
                _ => {
                    self.cache_completeness.write_details = false;
                    None
                }
            };
        } else {
            self.token_complete = false;
            self.cache_completeness.read = false;
            self.cache_completeness.write = false;
            self.cache_completeness.write_details = false;
        }
        if let Some(cost) = &record.cost {
            let amount = self
                .costs_by_currency
                .entry(cost.currency.as_str().to_owned())
                .or_default();
            *amount = amount
                .checked_add(cost.micros)
                .ok_or(StoreError::MalformedRecord)?;
        } else {
            self.cost_complete = false;
        }
        if let Some(revision) = &record.route.price_catalog_revision {
            self.catalog_revisions.insert(revision.clone());
        }
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        attempt_count: usize,
        has_records: bool,
    ) -> Result<SeatUsage, StoreError> {
        if self.attempts_with_usage.len() != attempt_count {
            self.token_complete = false;
            self.cost_complete = false;
            self.cache_completeness.read = false;
            self.cache_completeness.write = false;
            self.cache_completeness.write_details = false;
        }
        let coverage = |complete| {
            if has_records && complete {
                UsageCoverage::Complete
            } else {
                UsageCoverage::Partial
            }
        };
        let costs = self
            .costs_by_currency
            .into_iter()
            .map(|(currency, micros)| {
                Ok(CostAmount {
                    micros,
                    currency: hull_core::CurrencyCode::new(currency).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;
        self.token_total.cache_write_details = self
            .cache_completeness
            .write_details
            .then_some(self.cache_write_details)
            .flatten();
        if !self.cache_completeness.read {
            self.token_total.cache_read = None;
        }
        if !self.cache_completeness.write {
            self.token_total.cache_write = None;
        }
        if !has_records {
            self.status = UsageStatus::Unknown;
        }
        Ok(SeatUsage {
            status: self.status,
            token_coverage: coverage(self.token_complete),
            tokens: (self.token_record_count > 0).then_some(self.token_total),
            total_tokens: (self.token_record_count > 0 && self.total_tokens_known)
                .then_some(self.total_tokens),
            cost_coverage: coverage(self.cost_complete),
            costs,
            catalog_revisions: self.catalog_revisions.into_iter().collect(),
        })
    }
}

pub(crate) fn aggregate_usage(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    include_latest_completed: bool,
) -> Result<(SeatUsage, Option<UsageRecord>), StoreError> {
    let attempt_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND r.owner_seat=?2",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    let attempt_count = usize::try_from(attempt_count)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if attempt_count == 0 {
        return Ok((
            SeatUsage {
                status: UsageStatus::Unknown,
                token_coverage: UsageCoverage::Unknown,
                tokens: None,
                total_tokens: None,
                cost_coverage: UsageCoverage::Unknown,
                costs: Vec::new(),
                catalog_revisions: Vec::new(),
            },
            None,
        ));
    }
    let mut statement = transaction.prepare(
        "SELECT u.payload_json FROM usage_records u JOIN runs r ON r.id=u.run_id WHERE r.project_id=?1 AND r.owner_seat=?2 ORDER BY u.run_id,u.attempt_id,u.report_key",
    )?;
    let rows = statement.query_map(params![project.to_string(), seat.to_string()], |row| {
        row.get::<_, String>(0)
    })?;
    let mut usage = UsageAccumulator::new();
    let mut has_records = false;
    let mut latest_completed = None;
    for row in rows {
        let record = serde_json::from_str::<UsageRecord>(&row?)?;
        usage.add_record(&record)?;
        if include_latest_completed && record.terminal_reason == TerminalReason::Completed {
            // The query is ordered by the same composite keys as latest_completed, ascending.
            latest_completed = Some(record);
        }
        has_records = true;
    }
    Ok((usage.finish(attempt_count, has_records)?, latest_completed))
}

fn total_input_tokens_for_record(
    record: &UsageRecord,
    tokens: TokenUsage,
) -> Result<Option<u64>, StoreError> {
    match record.route.provider.as_str() {
        "anthropic" => match (tokens.cache_read, tokens.cache_write) {
            (Some(cache_read), Some(cache_write)) => Ok(Some(
                tokens
                    .input
                    .checked_add(cache_read)
                    .and_then(|input| input.checked_add(cache_write))
                    .ok_or(StoreError::MalformedRecord)?,
            )),
            _ => Ok(None),
        },
        "openai" => Ok(Some(tokens.input)),
        _ if tokens.cache_read.is_some_and(|count| count > 0)
            || tokens.cache_write.is_some_and(|count| count > 0) =>
        {
            Ok(None)
        }
        _ => Ok(Some(tokens.input)),
    }
}

fn add_cache_write_details(
    current: CacheWriteDetails,
    next: CacheWriteDetails,
) -> Result<Option<CacheWriteDetails>, StoreError> {
    let sum = |left: Option<u64>, right: Option<u64>| -> Result<Option<u64>, StoreError> {
        left.zip(right)
            .map(|(left, right)| left.checked_add(right).ok_or(StoreError::MalformedRecord))
            .transpose()
    };
    match (current, next) {
        (
            CacheWriteDetails::Anthropic {
                cache_write_5m: first_short_window,
                cache_write_1h: first_long_window,
            },
            CacheWriteDetails::Anthropic {
                cache_write_5m: second_short_window,
                cache_write_1h: second_long_window,
            },
        ) => Ok(Some(CacheWriteDetails::Anthropic {
            cache_write_5m: sum(first_short_window, second_short_window)?,
            cache_write_1h: sum(first_long_window, second_long_window)?,
        })),
        (
            CacheWriteDetails::OpenAi {
                cache_write_30m: first_short_window,
                cache_write_12h: first_long_window,
            },
            CacheWriteDetails::OpenAi {
                cache_write_30m: second_short_window,
                cache_write_12h: second_long_window,
            },
        ) => Ok(Some(CacheWriteDetails::OpenAi {
            cache_write_30m: sum(first_short_window, second_short_window)?,
            cache_write_12h: sum(first_long_window, second_long_window)?,
        })),
        _ => Ok(None),
    }
}
