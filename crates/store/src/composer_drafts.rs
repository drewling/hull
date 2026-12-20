use super::{OptionalExtension, SeatId, Store, StoreError, params};

/// The unsent composer state owned by one durable seat.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ComposerDraft {
    pub text: String,
    pub schedule: bool,
    pub token: Option<(usize, usize)>,
}

impl Store {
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

    /// Marks the legacy import durable before the source file is cleaned up.
    pub fn mark_composer_draft_legacy_imported(&self, seat: SeatId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT OR IGNORE INTO composer_draft_legacy_imports(seat_id) VALUES(?1)",
                [seat.to_string()],
            )?;
            Ok(())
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
            connection.execute(
                "INSERT OR IGNORE INTO composer_draft_legacy_imports(seat_id) VALUES(?1)",
                [seat.to_string()],
            )?;
            if draft.text.is_empty() {
                connection.execute(
                    "DELETE FROM composer_drafts WHERE seat_id=?1",
                    [seat.to_string()],
                )?;
                return Ok(());
            }
            let (start, end) = draft.token.map_or((None, None), |(start, end)| {
                (i64::try_from(start).ok(), i64::try_from(end).ok())
            });
            connection.execute(
                "INSERT INTO composer_drafts(seat_id,text,schedule,token_start,token_end)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(seat_id) DO UPDATE SET text=excluded.text,schedule=excluded.schedule,
                 token_start=excluded.token_start,token_end=excluded.token_end",
                params![seat.to_string(), draft.text, draft.schedule, start, end],
            )?;
            Ok(())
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
}
