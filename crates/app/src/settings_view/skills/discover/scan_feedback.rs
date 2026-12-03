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
            .is_some_and(|dismissed| std::rc::Rc::ptr_eq(dismissed, &identity))
        {
            return;
        }
        let discover_id = discover.entity_id();
        let dismiss = discover.downgrade();
        let dismissed = identity.clone();
        let weak = cx.weak_entity();
        window.push_toast(
            Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t load skill discovery.")
                .persistent()
                .with_dismiss("discover-read-dismiss")
                .on_dismiss(move |_, cx| {
                    dismiss
                        .update(cx, |discover, _| {
                            if discover
                                .read_error
                                .as_ref()
                                .is_some_and(|current| std::rc::Rc::ptr_eq(current, &dismissed))
                            {
                                discover.dismissed_read_error = Some(dismissed.clone());
                            }
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let identity = identity.clone();
                    crate::theme::toast_retry("discover-read-retry").on_click(move |_, _, cx| {
                        weak.update(cx, |view, cx| {
                            if !view.active {
                                return;
                            }
                            if let Some(discover) = view
                                .discover
                                .as_ref()
                                .filter(|item| item.entity_id() == discover_id)
                            {
                                discover.update(cx, |discover, cx| {
                                    if !discover.loading
                                        && discover.read_error.as_ref().is_some_and(|current| {
                                            std::rc::Rc::ptr_eq(current, &identity)
                                        })
                                    {
                                        discover.refresh(cx);
                                    }
                                });
                            }
                        })
                        .ok();
                    })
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
                    crate::theme::toast_retry("retry-skill-scan").on_click(move |_, window, cx| {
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
                    })
                }),
            cx,
        );
    }
}
