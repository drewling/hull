//! Runtime-backed global profile reads and controls.

use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{EventId, UserProfileSnapshot};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub(crate) enum ProfileChangeError {
    Closing,
    Runtime(hull_runtime::RuntimeError),
    RebuildRoute(String),
    Rebuild(hull_runtime::RuntimeError),
    ExecutorStopped,
}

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
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProfileChangeError::Closing)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = if project.is_none() {
                    hull_runtime::DecisionReadContext::for_local_user_including_host(projects)
                } else {
                    hull_runtime::DecisionReadContext::for_local_user(projects)
                        .map_err(ProfileChangeError::Runtime)?
                };
                runtime
                    .record_user_correction(&context, project, correction)
                    .await
                    .map_err(ProfileChangeError::Runtime)
            })
            .await
            .map_err(|_| ProfileChangeError::ExecutorStopped)?
    }

    pub async fn load_user_profile(&self) -> Result<UserProfileSnapshot, ProjectLoadError> {
        // The page loads this once and shows what it gets, so a full read queue is waited out
        // rather than shown as an error nobody retries.
        let Some(guard) = self.tracker.begin_when_available().await else {
            return Err(ProjectLoadError::ExecutorStopped);
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.user_profile().await
            })
            .await
            .map_err(super::map_join_error)?
            .map_err(ProjectLoadError::from)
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
        let route = self.resolve_start_route().map(|route| route.route);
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
                .map_err(ProfileChangeError::Runtime)?;
                if !needs_rewrite {
                    return Ok(());
                }
                let profile = runtime
                    .user_profile()
                    .await
                    .map_err(ProfileChangeError::Runtime)?;
                if profile.learning_enabled
                    && !profile.evidence.is_empty()
                    && (profile.forget_rebuild_required
                        || profile.new_evidence_count >= 8
                        || matches!(change, ProfileChange::Rewrite))
                {
                    let route = route.map_err(ProfileChangeError::RebuildRoute)?;
                    if let Err(error) = runtime.rewrite_user_profile(route, cancellation).await {
                        let already_rebuilt = error.is_revision_conflict()
                            && runtime.user_profile().await.is_ok_and(|profile| {
                                profile.learning_enabled
                                    && !profile.rewrite_required
                                    && !profile.text.trim().is_empty()
                            });
                        if !already_rebuilt {
                            return Err(ProfileChangeError::Rebuild(error));
                        }
                    }
                }
                Ok(())
            })
            .await
            .map_err(|_| ProfileChangeError::ExecutorStopped)?
    }
}
