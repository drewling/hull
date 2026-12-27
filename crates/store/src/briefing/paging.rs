mod cursor;
mod query;

use hull_core::{AwayBriefingPage, AwayBriefingPageInput, BriefingItem};
use rusqlite::{Connection, Transaction, TransactionBehavior};

use self::{
    cursor::{AwayBriefingCursor, CursorPagePosition},
    query::{CandidateQuery, hydrate_candidate, load_candidates},
};
use crate::{Store, StoreError};

const PAGE_SIZE: usize = 100;
const FETCH_SIZE: i64 = 101;

struct PreparedRequest {
    input: AwayBriefingPageInput,
    projects_json: String,
    cursor: Option<AwayBriefingCursor>,
}

struct PageData {
    entries: Vec<PageEntry>,
    cursor_position: Option<(String, String)>,
    start_activity_id: i64,
    high_water_activity_id: i64,
}

enum PageEntry {
    Item(BriefingItem),
    Decision(super::RawDecisionActivity),
}

impl Store {
    /// Reads one page of an Away briefing.
    ///
    /// Runtime must resolve the caller's current project authorization for every call; the
    /// cursor binds continuation to that supplied scope but grants no access itself.
    /// An open interval captures its activity high-water mark on the first page. The interval's
    /// blocker snapshot and activity membership/order stay fixed across continuation; mutable
    /// decision and task values are read in each page's own SQLite transaction.
    ///
    /// Evidence values identify durable references linked to the represented work or decision.
    /// They do not prove that the referenced file is still available or unchanged. Artifact
    /// consumers must perform their normal authorization and content-hash checks when opening it.
    ///
    /// # Errors
    /// Returns an error when scope, interval, cursor, stored records, or page bounds are invalid.
    pub fn away_briefing_page(
        &self,
        input: AwayBriefingPageInput,
    ) -> Result<AwayBriefingPage, StoreError> {
        let request = prepare_request(input)?;
        let page =
            self.with_connection(|connection| read_page_transaction(connection, &request))?;
        let mut items = Vec::with_capacity(page.entries.len());
        for entry in page.entries {
            match entry {
                PageEntry::Item(item) => items.push(item),
                PageEntry::Decision(activity) => {
                    if let Some(item) = super::decision_activity_item(&activity)? {
                        items.push(item);
                    }
                }
            }
        }
        items.sort_by(|left, right| {
            (right.occurred_at, &right.id).cmp(&(left.occurred_at, &left.id))
        });
        let next_cursor = page
            .cursor_position
            .map(|(last_at, last_id)| {
                AwayBriefingCursor::new(
                    &request.input.briefing,
                    CursorPagePosition {
                        start_activity_id: page.start_activity_id,
                        high_water_activity_id: page.high_water_activity_id,
                        last_occurred_at: last_at,
                        last_item_id: last_id,
                    },
                )?
                .encode()
            })
            .transpose()?;
        Ok(AwayBriefingPage {
            interval: request.input.briefing.interval,
            items,
            next_cursor,
        })
    }
}

fn prepare_request(mut input: AwayBriefingPageInput) -> Result<PreparedRequest, StoreError> {
    if input.briefing.authorized_projects.is_empty() && !input.briefing.include_host {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    input.briefing.authorized_projects.sort_unstable();
    input.briefing.authorized_projects.dedup();
    let projects = &input.briefing.authorized_projects;
    let projects_json = serde_json::to_string(projects)?;
    let cursor = input
        .cursor
        .as_deref()
        .map(|encoded| {
            let cursor = AwayBriefingCursor::decode(encoded)?;
            cursor.verify_scope(&input.briefing)?;
            Ok::<_, StoreError>(cursor)
        })
        .transpose()?;
    Ok(PreparedRequest {
        input,
        projects_json,
        cursor,
    })
}

fn read_page_transaction(
    connection: &mut Connection,
    request: &PreparedRequest,
) -> Result<PageData, StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let (start, high_water) = page_bounds(
        &transaction,
        request.input.briefing.interval,
        request.cursor.as_ref(),
    )?;
    let candidates = load_candidates(
        &transaction,
        &CandidateQuery {
            interval: request.input.briefing.interval,
            projects_json: &request.projects_json,
            include_host: request.input.briefing.include_host,
            start,
            high_water,
            cursor: request.cursor.as_ref(),
        },
    )?;
    let cursor_position = candidates
        .get(PAGE_SIZE - 1)
        .filter(|_| candidates.len() > PAGE_SIZE)
        .map(|candidate| (candidate.occurred_at.clone(), candidate.item_id.clone()));
    let mut entries = Vec::with_capacity(candidates.len().min(PAGE_SIZE));
    for candidate in candidates.into_iter().take(PAGE_SIZE) {
        entries.push(hydrate_candidate(&transaction, candidate, start)?);
    }
    transaction.commit()?;
    Ok(PageData {
        entries,
        cursor_position,
        start_activity_id: start,
        high_water_activity_id: high_water,
    })
}

fn page_bounds(
    transaction: &Transaction<'_>,
    interval_id: hull_core::AwayIntervalId,
    cursor: Option<&AwayBriefingCursor>,
) -> Result<(i64, i64), StoreError> {
    let (_, interval) = super::load_presence(transaction, Some(interval_id))?;
    interval.ok_or(StoreError::AwayBriefing(
        crate::AwayBriefingErrorKind::IntervalNotFound,
    ))?;
    let (start, ended_at): (i64, Option<i64>) = transaction.query_row(
        "SELECT start_activity_id,end_activity_id FROM away_intervals WHERE id=?1",
        [interval_id.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let high_water = match (cursor, ended_at) {
        (Some(cursor), _) => {
            if cursor.start_activity_id != start
                || ended_at.is_some_and(|ended| ended < cursor.high_water_activity_id)
            {
                return Err(StoreError::Read(crate::ReadErrorKind::InvalidCursor));
            }
            cursor.high_water_activity_id
        }
        (None, Some(end)) => end,
        (None, None) => {
            transaction.query_row("SELECT COALESCE(MAX(id),0) FROM activity", [], |row| {
                row.get(0)
            })?
        }
    };
    if start < 0 || high_water < start {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    Ok((start, high_water))
}
