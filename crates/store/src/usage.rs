use super::{SeatId, Store, StoreError, parse_id, seat_view::timestamp_text};
use hull_core::{
    MissionId, ProjectId, ResponseUsage, Timestamp, UsageBy, UsageSubject, UsageTotals,
};
use rusqlite::{Connection, params};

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

pub(crate) fn seat_usage_totals_in(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<UsageTotals, StoreError> {
    let sums = connection.query_row(
        "SELECT COALESCE(SUM(input_tokens),0),COALESCE(SUM(output_tokens),0),COALESCE(SUM(cache_read_tokens),0),COALESCE(SUM(cache_write_tokens),0),COALESCE(SUM(cost_microusd),0),COUNT(*),COUNT(cost_microusd) FROM usage WHERE project_id=?1 AND seat_id=?2",
        params![project.to_string(), seat.to_string()],
        |row| {
            Ok([
                row.get::<_, i64>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ])
        },
    )?;
    let [
        input,
        output,
        cache_read,
        cache_write,
        cost,
        responses,
        priced,
    ] = sums.map(from_sql);
    Ok(UsageTotals {
        subject: UsageSubject::Seat(seat),
        input_tokens: input?,
        output_tokens: output?,
        cache_read_tokens: cache_read?,
        cache_write_tokens: cache_write?,
        cost_microusd: cost?,
        responses: responses?,
        priced_responses: priced?,
    })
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
