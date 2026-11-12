//! Runtime-backed global profile reads and controls.

use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData};
use hull_core::{EventId, UserProfileSnapshot};
use tokio_util::sync::CancellationToken;

pub(crate) enum ProfileChange {
    Learning { revision: u64, enabled: bool },
    Forget { revision: u64, evidence: EventId },
    Reset { revision: u64 },
    Rewrite,
}

impl RuntimeProjectData {
    pub async fn load_user_profile(&self) -> Result<UserProfileSnapshot, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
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

    pub async fn change_user_profile(&self, change: ProfileChange) -> Result<(), String> {
        let cancellation = CancellationToken::new();
        let guard = self
            .tracker
            .begin_cancellable_operation(cancellation.clone())
            .ok_or_else(|| "Hull is closing. Reopen it to retry.".to_owned())?;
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
                .map_err(|error| error.to_string())?;
                if !needs_rewrite {
                    return Ok(());
                }
                let profile = runtime
                    .user_profile()
                    .await
                    .map_err(|error| error.to_string())?;
                if profile.learning_enabled
                    && !profile.evidence.is_empty()
                    && (profile.forget_rebuild_required
                        || profile.new_evidence_count >= 8
                        || matches!(change, ProfileChange::Rewrite))
                {
                    let route = route.map_err(|error| {
                        format!("Profile saved, but it could not be rebuilt: {error}")
                    })?;
                    if let Err(error) = runtime.rewrite_user_profile(route, cancellation).await {
                        let already_rebuilt = error.is_revision_conflict()
                            && runtime.user_profile().await.is_ok_and(|profile| {
                                profile.learning_enabled
                                    && !profile.rewrite_required
                                    && !profile.text.trim().is_empty()
                            });
                        if !already_rebuilt {
                            return Err(format!("Profile saved; rebuild failed: {error}"));
                        }
                    }
                }
                Ok(())
            })
            .await
            .map_err(|_| "Hull stopped before the profile change finished.".to_owned())?
    }
}
