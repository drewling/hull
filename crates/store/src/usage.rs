use super::{
    Store, StoreError, parse_id, seat_view::timestamp_text, seat_view::validate_seat_scope,
};
use hull_core::{
    AttemptId, MissionId, ProjectId, ResponseUsage, RunId, SeatId, Timestamp, TokenUsage, UsageBy,
    UsageSubject, UsageTotals,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Writes one provider response's usage.
    ///
    /// # Errors
    /// Returns a database error, such as an unknown run.
    pub fn record_usage(&self, usage: &ResponseUsage) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO usage(run_id,attempt,seat_id,project_id,mission_id,model,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,cost_microusd,at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    usage.run.to_string(),
                    usage.attempt.get(),
                    usage.seat.to_string(),
                    usage.project.map(|project| project.to_string()),
                    usage.mission.map(|mission| mission.to_string()),
                    &usage.model,
                    to_sql(usage.tokens.input)?,
                    to_sql(usage.tokens.output)?,
                    to_sql(usage.tokens.cache_read.unwrap_or_default())?,
                    to_sql(usage.tokens.cache_write.unwrap_or_default())?,
                    usage.cost_microusd.map(to_sql).transpose()?,
                    timestamp_text(Timestamp::now()),
                ],
            )?;
            Ok(())
        })
    }

    /// Reads the newest persisted provider response for one seat.
    ///
    /// # Errors
    /// Returns a database or decoding error, or when the seat does not exist.
    pub fn latest_response_usage_for_seat(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Option<ResponseUsage>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_seat_scope(&transaction, project, seat)?;
            let row = transaction
                .query_row(
                    "SELECT run_id,attempt,mission_id,model,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,cost_microusd
                     FROM usage WHERE project_id IS ?1 AND seat_id=?2
                     AND (input_tokens>0 OR output_tokens>0 OR cache_read_tokens>0 OR cache_write_tokens>0)
                     ORDER BY id DESC LIMIT 1",
                    params![project.map(|project| project.to_string()), seat.to_string()],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, i64>(5)?,
                            row.get::<_, i64>(6)?,
                            row.get::<_, i64>(7)?,
                            row.get::<_, Option<i64>>(8)?,
                        ))
                    },
                )
                .optional()?;
            transaction.commit()?;
            row.map(
                |(run, attempt, mission, model, input, output, cache_read, cache_write, cost)| {
                    let attempt = u32::try_from(attempt)
                        .ok()
                        .and_then(AttemptId::from_number)
                        .ok_or(StoreError::MalformedRecord)?;
                    Ok(ResponseUsage {
                        run: parse_id::<RunId>(&run)?,
                        attempt,
                        seat,
                        project,
                        mission: mission.as_deref().map(parse_id::<MissionId>).transpose()?,
                        model,
                        tokens: TokenUsage {
                            input: from_sql(input)?,
                            output: from_sql(output)?,
                            cache_read: Some(from_sql(cache_read)?),
                            cache_write: Some(from_sql(cache_write)?),
                            cache_write_details: None,
                        },
                        cost_microusd: cost.map(from_sql).transpose()?,
                    })
                },
            )
            .transpose()
        })
    }

    /// Sums the project's recorded usage per seat or per mission.
    ///
    /// # Errors
    /// Returns a database or decoding error.
    pub fn usage_totals(
        &self,
        project: ProjectId,
        by: UsageBy,
    ) -> Result<Vec<UsageTotals>, StoreError> {
        self.with_connection(|connection| usage_totals_in(connection, project, by))
    }
}

pub(crate) fn usage_totals_in(
    connection: &Connection,
    project: ProjectId,
    by: UsageBy,
) -> Result<Vec<UsageTotals>, StoreError> {
    let column = match by {
        UsageBy::Seat => "seat_id",
        UsageBy::Mission => "mission_id",
    };
    let mut statement = connection.prepare(&format!(
        "SELECT {column},SUM(input_tokens),SUM(output_tokens),SUM(cache_read_tokens),SUM(cache_write_tokens),COALESCE(SUM(cost_microusd),0),COUNT(*),COUNT(cost_microusd) FROM usage WHERE project_id=?1 AND {column} IS NOT NULL GROUP BY {column}"
    ))?;
    let rows = statement.query_map([project.to_string()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            [
                row.get::<_, i64>(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ],
        ))
    })?;
    let mut totals = Vec::new();
    for row in rows {
        let (key, sums) = row?;
        let subject = match by {
            UsageBy::Seat => UsageSubject::Seat(parse_id(&key)?),
            UsageBy::Mission => UsageSubject::Mission(parse_id(&key)?),
        };
        let [
            input,
            output,
            cache_read,
            cache_write,
            cost,
            responses,
            priced,
        ] = sums.map(from_sql);
        totals.push(UsageTotals {
            subject,
            input_tokens: input?,
            output_tokens: output?,
            cache_read_tokens: cache_read?,
            cache_write_tokens: cache_write?,
            cost_microusd: cost?,
            responses: responses?,
            priced_responses: priced?,
        });
    }
    Ok(totals)
}

fn to_sql(count: u64) -> Result<i64, StoreError> {
    i64::try_from(count).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))
}

fn from_sql(count: i64) -> Result<u64, StoreError> {
    u64::try_from(count).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}
