use std::rc::Rc;

use super::*;
use crate::toast_stack::{Notice, ToastWindowExt as _};
use hull_runtime::skills::discovery::GitHubSkillScanStatus;

pub(super) enum ScanSource {
    GitHub,
    #[cfg(feature = "offscreen-capture")]
    Scratch(PathBuf, gpui::BackgroundExecutor),
}

pub(super) fn scan_source(data: &RuntimeHostData, cx: &gpui::App) -> ScanSource {
    #[cfg(feature = "offscreen-capture")]
    if let Some(root) = capture::source(data, cx) {
        return ScanSource::Scratch(root, cx.background_executor().clone());
    }
    let _ = (data, cx);
    ScanSource::GitHub
}

pub(super) fn render_read_retry(
    view: &DiscoverSkillsView,
    identity: Rc<()>,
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

impl ScanSource {
    pub(super) async fn run(
        self,
        data: &RuntimeHostData,
        repository: GitHubSkillRepositoryId,
    ) -> Result<GitHubSkillScan, crate::runtime_data::ProjectCommandError> {
        match self {
            Self::GitHub => {
                data.submit_project_command(move |runtime| async move {
                    runtime.scan_github_skill_repository(repository).await
                })
                .await
            }
            #[cfg(feature = "offscreen-capture")]
            Self::Scratch(root, executor) => {
                executor.timer(capture::DELAY).await;
                Ok(capture::scan(&root, repository))
            }
        }
    }
}

impl SkillsView {
    pub(in crate::settings_view::skills) fn sync_discover_read_toast(
        &self,
        cx: &mut Context<Self>,
    ) {
        let window = self.window_handle;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, cx| view.show_discover_read_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_discover_read_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        let key = ("discover-read", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let Some(discover) = self.discover.as_ref().filter(|_| self.active) else {
            return;
        };
        let Some(identity) = discover.read(cx).read_error.clone() else {
            return;
        };
        if discover
            .read(cx)
            .dismissed_read_error
            .as_ref()
            .is_some_and(|dismissed| Rc::ptr_eq(dismissed, &identity))
        {
            return;
        }
        let dismiss = discover.downgrade();
        let dismissed = identity.clone();
        window.push_toast(
            Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t load skill repositories.")
                .with_dismiss("discover-read-dismiss")
                .on_dismiss(move |_, cx| {
                    dismiss
                        .update(cx, |discover, _| {
                            if discover.is_current_read_error(&dismissed) {
                                discover.dismissed_read_error = Some(dismissed.clone());
                            }
                        })
                        .ok();
                }),
            cx,
        );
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
