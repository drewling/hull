use hull_core::{
    Actor, AwayBriefing, AwayBriefingPage, AwayInterval, AwayIntervalId, AwayPolicy,
    SetPresenceInput,
};

use crate::{DecisionReadContext, Runtime, RuntimeError};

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
        let _operation = self.begin_public_operation()?;
        self.store_call(|store| store.latest_returned_away_interval())
            .await
    }

    /// Reads the current app-wide presence policy from the durable Store journal.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or
    /// [`RuntimeError::Store`] if the policy cannot be read from the Store.
    pub async fn away_policy(&self) -> Result<AwayPolicy, RuntimeError> {
        let _operation = self.begin_public_operation()?;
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

    /// Reads the complete briefing for the host-authorized local-user project scope.
    ///
    /// Store remains responsible for interval lookup, project authorization,
    /// and evidence boundaries.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or [`RuntimeError::Store`]
    /// if Store rejects the interval or cannot read the briefing.
    pub async fn away_briefing(
        &self,
        context: &DecisionReadContext,
        interval: AwayIntervalId,
    ) -> Result<AwayBriefing, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        let include_host = context.include_host;
        self.store_call(move |store| {
            store.away_briefing(hull_core::AwayBriefingInput {
                interval,

                authorized_projects: projects,
                include_host,
            })
        })
        .await
    }

    /// Reads one page of the briefing for the host-authorized local-user project scope.
    ///
    /// The caller must derive a fresh `DecisionReadContext` for every page request. Store binds
    /// the authorized scope and interval to the opaque cursor; cursors must not be logged.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or [`RuntimeError::Store`]
    /// if Store rejects the interval, cursor, or authorized scope.
    pub async fn away_briefing_page(
        &self,
        context: &DecisionReadContext,
        interval: AwayIntervalId,
        cursor: Option<String>,
    ) -> Result<AwayBriefingPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let briefing = hull_core::AwayBriefingInput {
            interval,
            authorized_projects: context.authorized_projects.clone(),
            include_host: context.include_host,
        };
        self.store_call(move |store| {
            store.away_briefing_page(hull_core::AwayBriefingPageInput { briefing, cursor })
        })
        .await
    }
}
