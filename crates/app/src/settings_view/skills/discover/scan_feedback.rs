use super::*;
use crate::toast_stack::{Failure, Notice, ToastWindowExt as _, defer_toast, sync_error_toast};
use hull_runtime::skills::discovery::GitHubSkillScanStatus;

pub(super) async fn scan(
    data: &RuntimeHostData,
    repository: GitHubSkillRepositoryId,
) -> Result<GitHubSkillScan, crate::runtime_data::ProjectCommandError> {
    data.submit_project_command(move |runtime| async move {
        runtime.scan_github_skill_repository(repository).await
    })
    .await
}

pub(super) fn render_read_retry(
    view: &DiscoverSkillsView,
    identity: Failure,
    cx: &mut Context<DiscoverSkillsView>,
) -> impl gpui::IntoElement {
    let weak = cx.weak_entity();
    crate::components::error_state(
        "discover-skills-read-retry",
        "Couldn’t load skill repositories.",
        view.loading,
        move |_, _, cx| {
            weak.update(cx, |view, cx| {
                // A press that outlives the page exit must not start a read.
                let active = view
                    .parent
                    .read_with(cx, |parent, _| parent.active)
                    .unwrap_or(false);
                if active && !view.loading && view.is_current_read_error(&identity) {
                    view.refresh(cx);
                }
            })
            .ok();
        },
        cx,
    )
}

impl SkillsView {
    pub(in crate::settings_view::skills) fn sync_discover_read_toast(
        &self,
        cx: &mut Context<Self>,
    ) {
        defer_toast(self.window_handle, cx, |view, window, cx| {
            let failure = view
                .discover
                .as_ref()
                .filter(|_| view.active)
                .and_then(|discover| discover.read(cx).read_error.clone());
            sync_error_toast(
                window,
                cx,
                Notice::error()
                    .id1::<Self>(("discover-read", cx.entity_id()))
                    .message("Couldn’t load skill repositories.")
                    .with_dismiss("discover-read-dismiss"),
                failure,
                |view, cx| {
                    view.discover
                        .as_ref()
                        .and_then(|discover| discover.read(cx).read_error.clone())
                },
                None,
            );
        });
    }
}

pub(super) struct PartialSkillScan;

impl DiscoverSkillsView {
    pub(super) fn has_incomplete_scan(&self, repository: &GitHubSkillRepositoryId) -> bool {
        self.scans.iter().any(|scan| {
            &scan.repository.id == repository
                && matches!(scan.status, GitHubSkillScanStatus::Incomplete(_))
        })
    }

    pub(super) fn apply_scan(
        &mut self,
        scan: GitHubSkillScan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let incomplete = matches!(scan.status, GitHubSkillScanStatus::Incomplete(_));
        let repository = scan.repository.id.clone();
        let key = format!("{}/{}", repository.owner, repository.repo);
        self.upsert_scan(scan);
        if !incomplete {
            window.remove_toast1::<PartialSkillScan>(key, cx);
            return;
        }
        let view = cx.weak_entity();
        let context = self.install_context.clone();
        window.push_toast(
            Notice::error()
                .id1::<PartialSkillScan>(key)
                .message("Some skills may be missing.")
                .action(move |_, cx| {
                    let notice = cx.weak_entity();
                    let view = view.clone();
                    let repository = repository.clone();
                    let context = context.clone();
                    crate::components::toast_retry("retry-skill-scan").on_click(
                        move |_, window, cx| {
                            let dismiss = view
                                .update(cx, |view, cx| {
                                    if context.is_cancelled() {
                                        return true;
                                    }
                                    if view.busy {
                                        return false;
                                    }
                                    if view.has_incomplete_scan(&repository) {
                                        view.scan_repository(repository.clone(), window, cx);
                                    }
                                    true
                                })
                                .unwrap_or(true);
                            if dismiss {
                                notice
                                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                                    .ok();
                            }
                        },
                    )
                }),
            cx,
        );
    }
}
