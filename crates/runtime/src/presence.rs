use hull_core::{Actor, AwayBriefing, AwayInterval, AwayIntervalId, AwayPolicy, SetPresenceInput};

use crate::{Runtime, RuntimeError};

impl Runtime {
    /// Reads the latest ended Away interval from the validated durable owner journal.
    ///
    /// Returns `None` before the first return. A newer active interval does not replace the
    /// previous returned interval, so its briefing remains available after a restart.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or
    /// [`RuntimeError::Store`] if the journal cannot be read or validated.
    pub async fn latest_returned_away_interval(
        &self,
    ) -> Result<Option<AwayInterval>, RuntimeError> {
        self.store_call(|store| store.latest_returned_away_interval())
            .await
    }

    /// Reads the current app-wide presence policy from the durable Store journal.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or
    /// [`RuntimeError::Store`] if the policy cannot be read from the Store.
    pub async fn away_policy(&self) -> Result<AwayPolicy, RuntimeError> {
        self.store_call(|store| store.away_policy()).await
    }

    /// Sets app-wide presence for the local user using optimistic revision checking.
    ///
    /// Runtime supplies the local-user actor rather than accepting an authority claim from the
    /// caller. Revision and interval validation remain owned by Store.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or [`RuntimeError::Store`]
    /// if Store rejects the command or cannot persist the presence update.
    pub async fn set_presence(&self, mut input: SetPresenceInput) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.actor = Actor::User;
        let previous = self.store_call(|store| store.away_policy()).await?;
        self.store_change(None, None, move |store| store.set_presence(input))
            .await?;
        if previous.mode != hull_core::PresenceMode::Away
            && input.mode == hull_core::PresenceMode::Away
        {
            crate::ask_user::route_waiting_away_questions(self).await;
        }
        Ok(())
    }

    /// Reads the local user's briefing across Hull chat and projects.
    ///
    /// # Errors
    /// Returns an error when the Store read cannot be admitted or the briefing cannot be read.
    pub async fn away_briefing(
        &self,
        interval: AwayIntervalId,
    ) -> Result<AwayBriefing, RuntimeError> {
        self.store_call(move |store| store.local_user_away_briefing(interval))
            .await
    }

    /// Reads one page of the local user's briefing with the current authorized scope.
    ///
    /// # Errors
    /// Returns an error when the read cannot be admitted or the page cannot be read.
    pub async fn away_briefing_page(
        &self,
        interval: AwayIntervalId,
        cursor: Option<String>,
    ) -> Result<hull_core::AwayBriefingPage, RuntimeError> {
        self.store_call(move |store| store.local_user_away_briefing_page(interval, cursor))
            .await
    }
}
