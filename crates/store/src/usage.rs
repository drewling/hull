use super::{Store, StoreError, parse_id, seat_view::timestamp_text};
use hull_core::{
    MissionId, ProjectId, ResponseUsage, RunId, SeatId, Timestamp, TokenUsage, UsageBy,
    UsageSubject, UsageTotals,
};
use rusqlite::{Connection, OptionalExtension, params};

impl Store {
    /// Writes one provider response's usage.
    ///
    /// # Errors
    /// Returns a database error, such as an unknown run.
    pub fn record_usage(
        &self,
        usage: &ResponseUsage,
        context_reading: bool,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO usage(run_id,attempt,seat_id,project_id,mission_id,model,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,cost_microusd,at,reported_cache_read,reported_cache_write,context_total,context_reading) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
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
                    usage.tokens.cache_read.map(to_sql).transpose()?,
                    usage.tokens.cache_write.map(to_sql).transpose()?,
                    usage.tokens.context_total.map(to_sql).transpose()?,
                    context_reading,
                ],
            )?;
            Ok(())
        })
    }

    /// Whether this run still belongs to the seat's selected-model context.
    ///
    /// # Errors
    /// Returns an error if the store cannot read the run.
    pub fn context_run_current(&self, seat: SeatId, run: RunId) -> Result<bool, StoreError> {
        self.with_connection(|connection| Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs JOIN seats ON seats.id=runs.seat_id WHERE runs.id=?1 AND seats.id=?2 AND runs.rewound=0 AND (seats.context_start_id>=0 OR runs.rowid>=-seats.context_start_id) AND runs.rowid > COALESCE((SELECT rowid FROM runs anchor WHERE anchor.id=seats.context_usage_after_run),0))",
            params![run.to_string(), seat.to_string()], |row| row.get(0),
        )?))
    }

    /// Returns the most recent trustworthy reading in the current conversation.
    ///
    /// # Errors
    /// Returns an error if the stored reading cannot be decoded.
    pub fn latest_context_usage(
        &self,
        seat: SeatId,
    ) -> Result<Option<(RunId, String, String, TokenUsage)>, StoreError> {
        self.with_connection(|connection| {
            let row = connection.query_row(
                "SELECT usage.run_id,runs.route_id,usage.model,usage.input_tokens,usage.output_tokens,usage.reported_cache_read,usage.reported_cache_write,usage.context_total
                 FROM usage JOIN runs ON runs.id=usage.run_id
                 WHERE usage.seat_id=?1 AND runs.rewound=0 AND usage.context_reading=1 AND usage.context_total IS NOT NULL
                   AND runs.rowid >= COALESCE((SELECT CASE WHEN context_start_id<0 THEN -context_start_id ELSE 0 END FROM seats WHERE id=?1),0)
                   AND runs.rowid > COALESCE((SELECT anchor.rowid FROM seats JOIN runs anchor ON anchor.id=seats.context_usage_after_run WHERE seats.id=?1),0)
                   AND runs.rowid >= COALESCE((SELECT start.rowid FROM chat_resets reset JOIN runs start ON start.id=reset.first_run WHERE reset.seat_id=?1 ORDER BY reset.id DESC LIMIT 1),0)
                 ORDER BY usage.id DESC LIMIT 1", [seat.to_string()], |row| Ok((
                    row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?, row.get::<_, i64>(4)?, row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<i64>>(6)?, row.get::<_, i64>(7)?,
                 )),
            ).optional()?;
            row.map(|(run, route, model, input, output, read, write, total)| Ok((
                parse_id(&run)?, route, model, TokenUsage {
                    input: from_sql(input)?, output: from_sql(output)?,
                    cache_read: read.map(from_sql).transpose()?, cache_write: write.map(from_sql).transpose()?,
                    context_total: Some(from_sql(total)?), cache_write_details: None,
                },
            ))).transpose()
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
        self.with_connection(|connection| usage_totals_in(connection, project, by, None))
    }

    /// Sums usage for one mission in the selected project, or returns zero totals.
    ///
    /// # Errors
    /// Returns a database or decoding error.
    pub fn mission_usage_totals(
        &self,
        project: ProjectId,
        mission: MissionId,
    ) -> Result<UsageTotals, StoreError> {
        self.with_connection(|connection| {
            let mut totals = usage_totals_in(connection, project, UsageBy::Mission, Some(mission))?;
            Ok(totals
                .pop()
                .unwrap_or(UsageTotals::empty(UsageSubject::Mission(mission))))
        })
    }
}

pub(crate) fn usage_totals_in(
    connection: &Connection,
    project: ProjectId,
    by: UsageBy,
    mission: Option<MissionId>,
) -> Result<Vec<UsageTotals>, StoreError> {
    let column = match by {
        UsageBy::Seat => "seat_id",
        UsageBy::Mission => "mission_id",
    };
    let mut statement = connection.prepare(&format!(
        "SELECT {column},SUM(input_tokens),SUM(output_tokens),SUM(cache_read_tokens),SUM(cache_write_tokens),COALESCE(SUM(cost_microusd),0),COUNT(*),COUNT(cost_microusd) FROM usage WHERE project_id=?1 AND {column} IS NOT NULL AND (?2 IS NULL OR mission_id=?2) GROUP BY {column}"
    ))?;
    let rows = statement.query_map(
        params![project.to_string(), mission.map(|id| id.to_string())],
        |row| {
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
        },
    )?;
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
    i64::try_from(count).map_err(|source| {
        StoreError::caused(
            StoreError::Read(crate::ReadErrorKind::LimitExceeded),
            source,
        )
    })
}

fn from_sql(count: i64) -> Result<u64, StoreError> {
    u64::try_from(count).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })
}
