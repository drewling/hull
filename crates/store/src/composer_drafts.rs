use super::{OptionalExtension, SeatId, Store, StoreError, params};
use hull_core::{ComposerDraft, MessageId};

/// Saves a draft for a seat that still exists; a deleted seat's draft has nowhere to return.
const UPSERT: &str = "INSERT INTO composer_drafts(seat_id,text,schedule,token_start,token_end)
     SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM seats WHERE id=?1)
     ON CONFLICT(seat_id) DO UPDATE SET text=excluded.text,schedule=excluded.schedule,
     token_start=excluded.token_start,token_end=excluded.token_end";

fn token_columns(token: Option<(usize, usize)>) -> (Option<i64>, Option<i64>) {
    token
        .and_then(|(start, end)| Some((i64::try_from(start).ok()?, i64::try_from(end).ok()?)))
        .unzip()
}

fn read_draft(
    connection: &rusqlite::Connection,
    seat: SeatId,
) -> Result<Option<ComposerDraft>, StoreError> {
    connection
        .query_row(
            "SELECT text,schedule,token_start,token_end FROM composer_drafts WHERE seat_id=?1",
            [seat.to_string()],
            |row| {
                let start: Option<i64> = row.get(2)?;
                let end: Option<i64> = row.get(3)?;
                Ok(ComposerDraft {
                    text: row.get(0)?,
                    schedule: row.get(1)?,
                    token: start.zip(end).and_then(|(start, end)| {
                        Some((usize::try_from(start).ok()?, usize::try_from(end).ok()?))
                    }),
                })
            },
        )
        .optional()
        .map_err(StoreError::from)
}

fn write_draft(
    connection: &rusqlite::Connection,
    seat: SeatId,
    draft: &ComposerDraft,
) -> Result<(), StoreError> {
    if draft.text.is_empty() {
        connection.execute(
            "DELETE FROM composer_drafts WHERE seat_id=?1",
            [seat.to_string()],
        )?;
    } else {
        let (start, end) = token_columns(draft.token);
        connection.execute(
            UPSERT,
            params![seat.to_string(), draft.text, draft.schedule, start, end],
        )?;
    }
    Ok(())
}

impl Store {
    /// Atomically returns a persisted queued message ahead of its seat's saved draft.
    pub fn take_back_into_composer_draft(
        &self,
        pending: Option<MessageId>,
        seat: SeatId,
        returned: &str,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            if let Some(pending) = pending
                && transaction.execute(
                    "DELETE FROM pending_messages WHERE id=?1",
                    [pending.to_string()],
                )? != 1
            {
                return Err(StoreError::from(rusqlite::Error::QueryReturnedNoRows));
            }
            let saved = read_draft(&transaction, seat)?.unwrap_or_default();
            // The composer's rule: blank text on either side keeps the other side alone.
            let draft = if saved.text.trim().is_empty() {
                ComposerDraft {
                    text: returned.to_owned(),
                    schedule: saved.schedule,
                    token: None,
                }
            } else if returned.trim().is_empty() {
                saved
            } else {
                let shift = returned.len() + 2;
                ComposerDraft {
                    text: format!("{returned}\n\n{}", saved.text),
                    schedule: saved.schedule,
                    token: saved.token.map(|(start, end)| (start + shift, end + shift)),
                }
            };
            write_draft(&transaction, seat, &draft)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Imports drafts saved in preferences by earlier versions. A draft saved here since wins,
    /// and drafts of seats that no longer exist are skipped.
    pub fn import_legacy_composer_drafts(
        &self,
        drafts: &[(SeatId, ComposerDraft)],
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            for (seat, draft) in drafts.iter().filter(|(_, draft)| !draft.text.is_empty()) {
                let (start, end) = token_columns(draft.token);
                transaction.execute(
                    "INSERT INTO composer_drafts(seat_id,text,schedule,token_start,token_end)
                     SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM seats WHERE id=?1)
                     ON CONFLICT(seat_id) DO NOTHING",
                    params![seat.to_string(), draft.text, draft.schedule, start, end],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Reads the durable unsent composer state for one seat.
    pub fn composer_draft(&self, seat: SeatId) -> Result<Option<ComposerDraft>, StoreError> {
        self.with_connection(|connection| read_draft(connection, seat))
    }

    /// Saves, or clears when empty, the unsent composer state for one seat.
    pub fn save_composer_draft(
        &self,
        seat: SeatId,
        draft: &ComposerDraft,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| write_draft(connection, seat, draft))
    }

    /// Clears a submitted draft only if the composer still contains that exact submission.
    ///
    /// A send receipt can arrive after its view switches seats. This compare-and-delete keeps a
    /// newer draft written by a later visit to that seat intact.
    pub fn clear_composer_draft_if_matches(
        &self,
        seat: SeatId,
        expected: &ComposerDraft,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let (start, end) = token_columns(expected.token);
            Ok(connection.execute(
                "DELETE FROM composer_drafts
                 WHERE seat_id=?1 AND text=?2 AND schedule=?3
                   AND token_start IS ?4 AND token_end IS ?5",
                params![
                    seat.to_string(),
                    expected.text,
                    expected.schedule,
                    start,
                    end
                ],
            )? != 0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ComposerDraft, Store};
    use hull_core::SeatId;

    #[test]
    fn drafts_are_saved_by_seat_and_clear_when_empty() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        let seat = SeatId::HULL_LEAD;
        let draft = ComposerDraft {
            text: "keep this".into(),
            schedule: true,
            token: Some((0, 4)),
        };

        store.save_composer_draft(seat, &draft).unwrap();
        assert_eq!(store.composer_draft(seat).unwrap(), Some(draft));
        store
            .save_composer_draft(seat, &ComposerDraft::default())
            .unwrap();
        assert_eq!(store.composer_draft(seat).unwrap(), None);
    }

    #[test]
    fn conditional_clear_preserves_a_newer_draft() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        let seat = SeatId::HULL_LEAD;
        let submitted = ComposerDraft {
            text: "submitted".into(),
            ..ComposerDraft::default()
        };
        let newer = ComposerDraft {
            text: "newer draft".into(),
            schedule: true,
            token: Some((0, 5)),
        };

        store.save_composer_draft(seat, &submitted).unwrap();
        assert!(
            store
                .clear_composer_draft_if_matches(seat, &submitted)
                .unwrap()
        );
        assert_eq!(store.composer_draft(seat).unwrap(), None);

        store.save_composer_draft(seat, &newer).unwrap();
        assert!(
            !store
                .clear_composer_draft_if_matches(seat, &submitted)
                .unwrap()
        );
        assert_eq!(store.composer_draft(seat).unwrap(), Some(newer));
    }

    #[test]
    fn legacy_import_keeps_newer_drafts_and_skips_deleted_seats() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        let seat = SeatId::HULL_LEAD;
        let newer = ComposerDraft {
            text: "newer".into(),
            ..ComposerDraft::default()
        };
        let legacy = ComposerDraft {
            text: "legacy".into(),
            schedule: true,
            token: Some((0, 3)),
        };

        store
            .import_legacy_composer_drafts(&[
                (seat, legacy.clone()),
                (SeatId::new(), legacy.clone()),
            ])
            .unwrap();
        assert_eq!(store.composer_draft(seat).unwrap(), Some(legacy.clone()));
        store.save_composer_draft(seat, &newer).unwrap();
        store
            .import_legacy_composer_drafts(&[(seat, legacy)])
            .unwrap();
        assert_eq!(store.composer_draft(seat).unwrap(), Some(newer));
    }

    #[test]
    fn taking_back_a_message_merges_it_atomically_into_the_composer_draft() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        let seat = SeatId::HULL_LEAD;
        store
            .save_composer_draft(
                seat,
                &ComposerDraft {
                    text: "newer draft".into(),
                    schedule: true,
                    token: Some((0, 5)),
                },
            )
            .unwrap();

        store
            .take_back_into_composer_draft(None, seat, "returned message")
            .unwrap();

        assert_eq!(
            store.composer_draft(seat).unwrap(),
            Some(ComposerDraft {
                text: "returned message\n\nnewer draft".into(),
                schedule: true,
                token: Some((18, 23)),
            })
        );
    }
}
