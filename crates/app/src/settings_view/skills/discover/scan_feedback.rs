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

pub(super) struct PartialSkillScan;

impl DiscoverSkillsView {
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
        let host = self.data.clone();
        let project = self.project;
        window.push_toast(
            Notice::error()
                .id1::<PartialSkillScan>(key)
                .message("Some sources couldn’t load.")
                .action(move |_, cx| {
                    let notice = cx.weak_entity();
                    let view = view.clone();
                    let repository = repository.clone();
                    let host = host.clone();
                    crate::theme::toast_retry("retry-skill-scan").on_click(move |_, window, cx| {
                        let dismiss = view
                            .update(cx, |view, cx| {
                                if view.project != project
                                    || !host.as_ref().is_some_and(|host| {
                                        view.data.as_ref().is_some_and(|data| data.same_host(host))
                                    })
                                {
                                    return true;
                                }
                                if view.busy {
                                    return false;
                                }
                                if view.scans.iter().any(|scan| {
                                    scan.repository.id == repository
                                        && matches!(
                                            scan.status,
                                            GitHubSkillScanStatus::Incomplete(_)
                                        )
                                }) {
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
