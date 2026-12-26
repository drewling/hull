//! Runtime-backed global profile reads and controls.

use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{EventId, UserProfileSnapshot};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub(crate) enum ProfileChangeError {
    Closing,
    Runtime,
    RebuildRoute,
    Rebuild,
    RevisionConflict,
    ExecutorStopped,
}

#[derive(Clone, Copy)]
pub(crate) enum ProfileChange {
    Learning { revision: u64, enabled: bool },
    Forget { revision: u64, evidence: EventId },
    Reset { revision: u64 },
    Rewrite,
}

impl RuntimeHostData {
    pub(crate) async fn record_user_correction(
        &self,
        projects: Vec<hull_core::ProjectId>,
        project: Option<hull_core::ProjectId>,
        correction: hull_core::user_profile::UserCorrection,
    ) -> Result<hull_core::user_profile::UserCorrectionOutcome, ProfileChangeError> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                let context =
                    hull_runtime::DecisionReadContext::for_local_detail(projects, project)
                        .map_err(|_| ProfileChangeError::Runtime)?;
                runtime
                    .record_user_correction(&context, project, correction)
                    .await
                    .map_err(|error| {
                        if error.is_revision_conflict() {
                            ProfileChangeError::RevisionConflict
                        } else {
                            ProfileChangeError::Runtime
                        }
                    })
            })
            .await
            .map_err(|error| match error {
                hull_runtime::ReadExecutionError::Closed => ProfileChangeError::Closing,
                _ => ProfileChangeError::ExecutorStopped,
            })?
    }

    pub async fn load_user_profile(&self) -> Result<UserProfileSnapshot, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move { runtime.user_profile().await })
            .await
    }

    pub async fn change_user_profile(
        &self,
        change: ProfileChange,
    ) -> Result<(), ProfileChangeError> {
        let cancellation = CancellationToken::new();
        let guard = self
            .tracker
            .begin_cancellable_operation(cancellation.clone())
            .ok_or(ProfileChangeError::Closing)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let needs_rewrite = match change {
                    ProfileChange::Learning { revision, enabled } => runtime
                        .set_profile_learning(revision, enabled)
                        .await
                        .map(|()| enabled),
                    ProfileChange::Forget { revision, evidence } => runtime
                        .forget_profile_evidence(revision, evidence)
                        .await
                        .map(|()| true),
                    ProfileChange::Reset { revision } => {
                        runtime.reset_user_profile(revision).await.map(|()| false)
                    }
                    ProfileChange::Rewrite => Ok(true),
                }
                .map_err(|_| ProfileChangeError::Runtime)?;
                if !needs_rewrite {
                    return Ok(());
                }
                // Any requested change has already committed; this read prepares the rebuild.
                let profile = runtime
                    .user_profile()
                    .await
                    .map_err(|_| ProfileChangeError::Rebuild)?;
                if profile.learning_enabled && !profile.evidence.is_empty() {
                    let update = if matches!(change, ProfileChange::Rewrite) {
                        hull_runtime::ProfileUpdate::WhenStale
                    } else {
                        hull_runtime::ProfileUpdate::WhenDue
                    };
                    runtime
                        .update_user_profile(update, cancellation)
                        .await
                        .map_err(|error| match error {
                            hull_runtime::RuntimeError::SeatModelRouteUnavailable => {
                                ProfileChangeError::RebuildRoute
                            }
                            _ => ProfileChangeError::Rebuild,
                        })?;
                }
                Ok(())
            })
            .await
            .map_err(|_| ProfileChangeError::ExecutorStopped)?
    }
}
