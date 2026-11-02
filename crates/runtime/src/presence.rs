use hull_core::{
    Actor, AwayInterval, AwayIntervalId, AwayPolicy, BriefingCursor, BriefingPage, SetPresenceInput,
};
use hull_store::CommitReceipt;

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

    /// Sets app-wide presence for the local user using the Store's replay-safe command contract.
    ///
    /// Runtime supplies the local-user actor rather than accepting an authority claim from the
    /// caller. Revision and interval validation remain owned by Store.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or [`RuntimeError::Store`]
    /// if Store rejects the command or cannot persist the presence update.
    pub async fn set_presence(
        &self,
        mut input: SetPresenceInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.actor = Actor::User;
        self.store_call(move |store| store.set_presence(input))
            .await
    }

    /// Reads one bounded briefing page for the host-authorized local-user project scope.
    ///
    /// Store remains responsible for cursor validation, interval lookup, project authorization,
    /// and evidence boundaries.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime is shutting down, or [`RuntimeError::Store`]
    /// if Store rejects the cursor or interval, or cannot read the requested page. If the scan
    /// stops at an oversized event, the page carries the readable projection and an explicit
    /// incomplete-scope marker without a continuation cursor.
    pub async fn briefing_page(
        &self,
        context: &DecisionReadContext,
        interval: AwayIntervalId,
        cursor: Option<BriefingCursor>,
        limit: usize,
    ) -> Result<BriefingPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.briefing_page(hull_core::BriefingPageInput {
                interval,
                actor: Actor::User,
                authorized_projects: projects,
                cursor,
                limit,
            })
        })
        .await
    }
}
