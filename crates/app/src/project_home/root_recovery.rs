use super::{
    ProjectHomeLoadOutcome, ProjectHomeModel, ProjectRecoveryIssue, ProjectRootRecoveryFeedback,
};

pub(super) fn apply(model: &mut ProjectHomeModel, outcome: &ProjectHomeLoadOutcome) {
    let observed_roster = outcome
        .roster
        .as_ref()
        .ok()
        .filter(|roster| roster.project.id == model.project);
    let observed_root = observed_roster.and_then(|roster| roster.project.root.clone());
    if observed_roster.is_some() {
        let fallback_is_verified = observed_roster
            .is_some_and(|roster| roster.project.root.is_none())
            && outcome.legacy_rootless_fallback_verified;
        model.legacy_rootless_fallback_path = fallback_is_verified
            .then(|| outcome.legacy_rootless_fallback_path.clone())
            .flatten();
    }
    let folder_health_confirmed = outcome.folder_health_confirmed
        && outcome
            .roster
            .as_ref()
            .is_ok_and(|roster| roster.project.id == model.project);
    let folder_issue = outcome.folder_issue;
    model.folder_issue = folder_issue;
    if let Some(
        issue @ (ProjectRecoveryIssue::MissingRoot | ProjectRecoveryIssue::RootUnavailable),
    ) = folder_issue
    {
        if model.root_recovery_issue != Some(issue)
            && model.root_recovery_feedback != ProjectRootRecoveryFeedback::Checking
        {
            model.root_recovery_feedback = ProjectRootRecoveryFeedback::Idle;
        }
        model.root_recovery_issue = Some(issue);
        model.root_recovery_path =
            observed_root.or_else(|| outcome.legacy_rootless_fallback_path.clone());
    } else if folder_health_confirmed
        && !matches!(
            model.root_recovery_feedback,
            ProjectRootRecoveryFeedback::Checking
                | ProjectRootRecoveryFeedback::CouldNotFinishRecovery
        )
    {
        model.root_recovery_issue = None;
        model.root_recovery_path = None;
        model.root_recovery_feedback = ProjectRootRecoveryFeedback::Idle;
    }
}
