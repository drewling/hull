use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::{RuntimeHostData, TakenBackMessage, seat_message::composer_message};
use hull_core::{ComposerDraft, RunId, SeatId};

/// Unsent composer text that typing changed but the Store has not saved yet.
///
/// Typing replaces a seat's entry without waiting for the Store. One saver at a time writes the
/// entries and removes each only if it is unchanged, so an older copy never lands over a newer one
/// and an entry leaves only once it is durable.
#[derive(Clone, Default)]
pub(crate) struct ComposerDrafts {
    pending: Arc<Mutex<HashMap<SeatId, ComposerDraft>>>,
    saving: Arc<tokio::sync::Mutex<()>>,
}

impl ComposerDrafts {
    fn pending(&self) -> MutexGuard<'_, HashMap<SeatId, ComposerDraft>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl RuntimeHostData {
    /// Remembers the newest draft of a seat; `save_queued_composer_drafts` writes it.
    pub(crate) fn queue_composer_draft(&self, seat: SeatId, draft: ComposerDraft) {
        self.composer_drafts.pending().insert(seat, draft);
    }

    pub(crate) fn has_queued_composer_drafts(&self) -> bool {
        !self.composer_drafts.pending().is_empty()
    }

    /// A seat's draft that is not saved yet, which is newer than the Store's.
    pub(crate) fn queued_composer_draft(&self, seat: SeatId) -> Option<ComposerDraft> {
        self.composer_drafts.pending().get(&seat).cloned()
    }

    /// The newest unsent draft of a seat, empty drafts as `None`.
    pub(crate) async fn composer_draft(
        &self,
        seat: SeatId,
    ) -> Result<Option<ComposerDraft>, String> {
        if let Some(draft) = self.queued_composer_draft(seat) {
            return Ok(Some(draft).filter(|draft| !draft.text.is_empty()));
        }
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move { runtime.composer_draft(seat).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    /// Saves every queued draft, including ones queued while it runs. A failed draft stays queued
    /// for the next save.
    pub(crate) async fn save_queued_composer_drafts(&self) -> Result<(), String> {
        let _saving = self.composer_drafts.saving.lock().await;
        self.save_queued_composer_drafts_locked().await
    }

    async fn save_queued_composer_drafts_locked(&self) -> Result<(), String> {
        loop {
            let next = self
                .composer_drafts
                .pending()
                .iter()
                .next()
                .map(|(seat, draft)| (*seat, draft.clone()));
            let Some((seat, draft)) = next else {
                return Ok(());
            };
            let runtime = self.runtime.clone();
            let saved = draft.clone();
            self.executor
                .spawn(async move { runtime.save_composer_draft(seat, saved).await })
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            let mut pending = self.composer_drafts.pending();
            if pending.get(&seat) == Some(&draft) {
                pending.remove(&seat);
            }
        }
    }

    /// Clears a submitted draft from a seat the view has left, unless a newer draft replaced it.
    pub(crate) async fn clear_composer_draft_if_matches(
        &self,
        seat: SeatId,
        expected: ComposerDraft,
    ) -> Result<bool, String> {
        let _saving = self.composer_drafts.saving.lock().await;
        self.save_queued_composer_drafts_locked().await?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                runtime
                    .clear_composer_draft_if_matches(seat, expected)
                    .await
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    /// Takes back a message still waiting for its busy seat into that seat's saved draft and
    /// returns what the user wrote; None once the seat has read it. Queued drafts are saved first,
    /// so the Store puts the message ahead of the newest text.
    pub(crate) async fn take_back_seat_message(
        &self,
        run: RunId,
    ) -> Result<Option<TakenBackMessage>, String> {
        let _saving = self.composer_drafts.saving.lock().await;
        self.save_queued_composer_drafts_locked().await?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                Ok::<_, hull_runtime::RuntimeError>(
                    match runtime.take_back_seat_message(run).await? {
                        Some(message) => Some(composer_message(&runtime, &message).await),
                        None => None,
                    },
                )
            })
            .await
            .map_err(|_| "Hull stopped before the message could be taken back.".to_owned())?
            .map_err(|error| error.to_string())
    }
}
