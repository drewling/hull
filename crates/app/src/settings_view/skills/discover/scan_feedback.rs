use super::*;
use crate::toast_stack::{Notice, ToastWindowExt as _};
use hull_runtime::skills::discovery::GitHubSkillScanStatus;

struct PartialSkillScan;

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
        window.push_toast(
            Notice::error()
                .id1::<PartialSkillScan>(key)
                .message("Some sources couldn’t load.")
                .action(move |_, cx| {
                    let notice = cx.weak_entity();
                    let view = view.clone();
                    let repository = repository.clone();
                    crate::theme::toast_retry("retry-skill-scan").on_click(move |_, window, cx| {
                        let dismiss = view
                            .update(cx, |view, cx| {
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
