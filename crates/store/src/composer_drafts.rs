use super::{OptionalExtension, SeatId, Store, StoreError, params};
use hull_core::MessageId;

/// The unsent composer state owned by one durable seat.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ComposerDraft {
    pub text: String,
    pub schedule: bool,
    pub token: Option<(usize, usize)>,
}

impl Store {
    /// Atomically returns a persisted queued message to its destination composer's draft.
    pub fn take_back_into_composer_draft(
        &self,
        pending: Option<MessageId>,
        seat: SeatId,
        returned: &str,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            if let Some(pending) = pending {
                if transaction.execute("DELETE FROM pending_messages WHERE id=?1", [pending.to_string()])? != 1 {
                    return Err(StoreError::from(rusqlite::Error::QueryReturnedNoRows));
                }
            }
            let existing: Option<(String, bool, Option<i64>, Option<i64>)> = transaction.query_row(
                "SELECT text,schedule,token_start,token_end FROM composer_drafts WHERE seat_id=?1",
                [seat.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            ).optional()?;
            let (text, schedule, start, end) = existing.unwrap_or_default();
            let merged = if text.is_empty() { returned.to_owned() } else { format!("{returned}\n\n{text}") };
            let shift = if text.is_empty() { 0 } else { i64::try_from(returned.len() + 2).unwrap_or(i64::MAX) };
            transaction.execute("INSERT OR IGNORE INTO composer_draft_legacy_imports(seat_id) VALUES(?1)", [seat.to_string()])?;
            transaction.execute("INSERT INTO composer_drafts(seat_id,text,schedule,token_start,token_end) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(seat_id) DO UPDATE SET text=excluded.text,schedule=excluded.schedule,token_start=excluded.token_start,token_end=excluded.token_end", params![seat.to_string(), merged, schedule, start.map(|value| value + shift), end.map(|value| value + shift)])?;
            transaction.commit()?;
            Ok(())
        })
    }
    pub fn import_legacy_composer_draft(
        &self,
        seat: SeatId,
        draft: &ComposerDraft,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            let imported: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM composer_draft_legacy_imports WHERE seat_id=?1)", [seat.to_string()], |row| row.get(0))?;
            if imported { return Ok(false); }
            if !draft.text.is_empty() {
                transaction.execute("INSERT INTO composer_drafts(seat_id,text,schedule,token_start,token_end) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(seat_id) DO NOTHING", params![seat.to_string(), draft.text, draft.schedule, draft.token.map(|token| i64::try_from(token.0).ok()).flatten(), draft.token.map(|token| i64::try_from(token.1).ok()).flatten()])?;
            }
            transaction.execute("INSERT INTO composer_draft_legacy_imports(seat_id) VALUES(?1)", [seat.to_string()])?;
            transaction.commit()?;
            Ok(true)
        })
    }
    /// Whether legacy file-backed state for this seat has been imported into the Store.
    pub fn composer_draft_legacy_imported(&self, seat: SeatId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM composer_draft_legacy_imports WHERE seat_id=?1)",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .map_err(StoreError::from)
        })
    }

    /// Reads the durable unsent composer state for one seat.
    pub fn composer_draft(&self, seat: SeatId) -> Result<Option<ComposerDraft>, StoreError> {
        self.with_connection(|connection| {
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
        })
    }

    /// Saves or clears the unsent composer state for one existing seat.
    pub fn save_composer_draft(
        &self,
        seat: SeatId,
        draft: &ComposerDraft,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction.execute(
                "INSERT OR IGNORE INTO composer_draft_legacy_imports(seat_id) VALUES(?1)",
                [seat.to_string()],
            )?;
            if draft.text.is_empty() {
                transaction.execute(
                    "DELETE FROM composer_drafts WHERE seat_id=?1",
                    [seat.to_string()],
                )?;
                transaction.commit()?;
                return Ok(());
            }
            let (start, end) = draft.token.map_or((None, None), |(start, end)| {
                (i64::try_from(start).ok(), i64::try_from(end).ok())
            });
            transaction.execute(
                "INSERT INTO composer_drafts(seat_id,text,schedule,token_start,token_end)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(seat_id) DO UPDATE SET text=excluded.text,schedule=excluded.schedule,
                 token_start=excluded.token_start,token_end=excluded.token_end",
                params![seat.to_string(), draft.text, draft.schedule, start, end],
            )?;
            transaction.commit()?;
            Ok(())
        })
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
            let (start, end) = expected.token.map_or((None, None), |(start, end)| {
                (i64::try_from(start).ok(), i64::try_from(end).ok())
            });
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
    fn imported_legacy_draft_cannot_return_after_a_later_clear() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        let seat = SeatId::HULL_LEAD;
        let legacy = ComposerDraft {
            text: "legacy".into(),
            ..ComposerDraft::default()
        };

        assert!(store.import_legacy_composer_draft(seat, &legacy).unwrap());
        store
            .save_composer_draft(seat, &ComposerDraft::default())
            .unwrap();
        assert!(!store.import_legacy_composer_draft(seat, &legacy).unwrap());
        assert_eq!(store.composer_draft(seat).unwrap(), None);
    }

    #[test]
    fn user_clear_before_hydration_prevents_stale_legacy_import() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::open(data.path().join("hull.sqlite")).unwrap();
        let seat = SeatId::HULL_LEAD;
        let legacy = ComposerDraft {
            text: "stale legacy text".into(),
            ..ComposerDraft::default()
        };

        // A user can type and delete before background legacy hydration finishes. The empty
        // save must still supersede the old preferences draft atomically enough that it cannot
        // reappear when hydration reaches its import step.
        store
            .save_composer_draft(seat, &ComposerDraft::default())
            .unwrap();
        assert!(!store.import_legacy_composer_draft(seat, &legacy).unwrap());
        assert_eq!(store.composer_draft(seat).unwrap(), None);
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
