use super::*;

impl DecisionsView {
    pub(super) fn render_review_links(
        &self,
        links: &[hull_core::ReviewLink],
        project: ProjectId,
        decision: DecisionId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Review links"),
            )
            .children(links.iter().enumerate().map(|(index, link)| {
                let (kind, target) = Self::review_link_display(link);
                let label = link.display_label();
                let tooltip = format!("{kind}: {label} · {target}");
                let accessibility_label = format!("Open {kind}: {label}");
                let is_pending = self.review_link_activation_pending.as_ref().is_some_and(
                    |(pending_decision, pending_link)| {
                        *pending_decision == decision && pending_link == link
                    },
                );
                let notice = self
                    .review_link_notice
                    .as_ref()
                    .filter(|notice| notice.decision == decision && notice.link == *link)
                    .map(|notice| notice.kind);
                let can_activate =
                    !is_pending && notice.is_none_or(ReviewLinkNoticeKind::can_retry);
                let action_icon = can_activate.then_some(match link {
                    hull_core::ReviewLink::Url { .. } => IconName::ExternalLink,
                    hull_core::ReviewLink::ProjectFile { .. }
                    | hull_core::ReviewLink::Artifact { .. } => IconName::Folder,
                });
                let row_content =
                    Self::render_review_link_row_content(kind, label, target, action_icon, theme);

                let row = if can_activate {
                    let click_link = link.clone();
                    let row = HullRow::new(("review-link", index), theme)
                        .focusable()
                        .accessibility_label(accessibility_label)
                        .tooltip(tooltip)
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.activate_review_link(project, decision, click_link.clone(), cx);
                        }))
                        .child(row_content);
                    let key_link = link.clone();
                    let key_handler =
                        cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if !event.is_held
                                && matches!(event.keystroke.key.as_str(), "enter" | "space")
                            {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.activate_review_link(project, decision, key_link.clone(), cx);
                            }
                        });
                    div().on_key_down(key_handler).child(row).into_any_element()
                } else {
                    div().w_full().py_1().child(row_content).into_any_element()
                };

                let mut item = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(row);
                if let Some(status) = Self::render_review_link_status(is_pending, notice, theme) {
                    item = item.child(status);
                }

                let pending_confirmation = self
                    .pending_review_url_confirmation
                    .as_ref()
                    .filter(|pending| pending.decision == decision && pending.link == *link);
                if let Some(pending) = pending_confirmation {
                    item = item.child(Self::render_review_url_confirmation(
                        pending.project,
                        pending.decision,
                        &pending.link,
                        index,
                        theme,
                        cx,
                    ));
                }
                item.into_any_element()
            }))
    }

    fn render_review_link_row_content(
        kind: &'static str,
        label: String,
        target: String,
        action_icon: Option<IconName>,
        theme: &Theme,
    ) -> gpui::Div {
        let kind = div()
            .w(px(INBOX_REVIEW_LINK_KIND_WIDTH))
            .flex_shrink_0()
            .truncate()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(kind);
        let label_and_target = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(BODY_SIZE))
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(target),
            );

        let mut content = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(kind)
            .child(label_and_target);
        if let Some(icon) = action_icon {
            content = content.child(
                Icon::new(icon)
                    .size(px(ICON_SIZE_SM))
                    .text_color(theme.text_muted),
            );
        }
        content
    }

    fn render_review_link_status(
        is_pending: bool,
        notice: Option<ReviewLinkNoticeKind>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        let message = if is_pending {
            "Checking this link…"
        } else {
            notice?.message()
        };

        Some(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(message),
        )
    }

    fn render_review_url_confirmation(
        project: ProjectId,
        decision: DecisionId,
        link: &hull_core::ReviewLink,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let hull_core::ReviewLink::Url { target, .. } = link else {
            return div();
        };
        let (destination, full_destination) = Self::review_url_confirmation_copy(target);
        let confirm_link = link.clone();
        let cancel_link = link.clone();
        let escape_link = link.clone();
        let key_handler = cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
            if !event.is_held && event.keystroke.key == "escape" {
                window.prevent_default();
                cx.stop_propagation();
                this.cancel_review_url_confirmation(project, decision, &escape_link, cx);
            }
        });

        div()
            .w_full()
            .pl(px(spacing::LG))
            .pt(px(spacing::XS))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .border_t_1()
            .border_color(theme.border)
            .on_key_down(key_handler)
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .child(format!("Open {destination} in your browser?")),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(full_destination),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new(("review-link-url-cancel", index))
                            .label("Cancel")
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_review_url_confirmation(
                                    project,
                                    decision,
                                    &cancel_link,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(("review-link-url-open", index))
                            .label("Open")
                            .small()
                            .primary()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_review_url_confirmation(
                                    project,
                                    decision,
                                    confirm_link.clone(),
                                    cx,
                                );
                            })),
                    ),
            )
    }

    fn activate_review_link(
        &mut self,
        project: ProjectId,
        decision: DecisionId,
        link: hull_core::ReviewLink,
        cx: &mut Context<Self>,
    ) {
        self.notices.error = None;
        self.notices.toast = None;
        self.invalidate_review_link_activation();
        if !self.selected_review_link_is_current(decision, &link) {
            self.review_link_notice = Some(ReviewLinkNotice {
                decision,
                link,
                kind: ReviewLinkNoticeKind::CouldNotOpen,
            });
            cx.notify();
            return;
        }
        if matches!(link, hull_core::ReviewLink::Url { .. }) {
            self.pending_review_url_confirmation = Some(PendingReviewUrlConfirmation {
                project,
                decision,
                link,
            });
            cx.notify();
            return;
        }
        self.start_review_link_activation(project, decision, link, cx);
    }

    fn confirm_review_url_confirmation(
        &mut self,
        project: ProjectId,
        decision: DecisionId,
        link: hull_core::ReviewLink,
        cx: &mut Context<Self>,
    ) {
        let is_pending = self
            .pending_review_url_confirmation
            .as_ref()
            .is_some_and(|pending| {
                pending.project == project && pending.decision == decision && pending.link == link
            });
        if !is_pending {
            return;
        }
        self.invalidate_review_link_activation();
        if !self.selected_review_link_is_current(decision, &link) {
            self.review_link_notice = Some(ReviewLinkNotice {
                decision,
                link,
                kind: ReviewLinkNoticeKind::CouldNotOpen,
            });
            cx.notify();
            return;
        }
        self.start_review_link_activation(project, decision, link, cx);
    }

    fn cancel_review_url_confirmation(
        &mut self,
        project: ProjectId,
        decision: DecisionId,
        link: &hull_core::ReviewLink,
        cx: &mut Context<Self>,
    ) {
        let matches_pending =
            self.pending_review_url_confirmation
                .as_ref()
                .is_some_and(|pending| {
                    pending.project == project
                        && pending.decision == decision
                        && pending.link == *link
                });
        if matches_pending {
            self.pending_review_url_confirmation = None;
            cx.notify();
        }
    }

    fn start_review_link_activation(
        &mut self,
        project: ProjectId,
        decision: DecisionId,
        link: hull_core::ReviewLink,
        cx: &mut Context<Self>,
    ) {
        self.review_link_activation_pending = Some((decision, link.clone()));
        let request_id = self.review_link_activation_request_id;
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        let completion_link = link.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data
                .authorized_review_link_activation(projects, project, decision, link)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.complete_review_link_activation(
                    request_id,
                    decision,
                    completion_link,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    fn complete_review_link_activation(
        &mut self,
        request_id: u64,
        decision: DecisionId,
        link: hull_core::ReviewLink,
        result: Result<
            Option<hull_runtime::ReviewLinkActivation>,
            crate::shell::runtime_data::ProjectLoadError,
        >,
        cx: &mut Context<Self>,
    ) {
        if !self.review_link_activation_is_current(request_id, decision, &link) {
            return;
        }
        self.review_link_activation_pending = None;
        match result {
            Ok(Some(hull_runtime::ReviewLinkActivation::ExternalUrl(url))) => {
                if matches!(link, hull_core::ReviewLink::Url { .. }) {
                    self.review_link_notice = None;
                    cx.open_url(url.as_str());
                } else {
                    self.set_review_link_notice(decision, link, ReviewLinkNoticeKind::CouldNotOpen);
                }
            }
            Ok(Some(hull_runtime::ReviewLinkActivation::FinderReveal {
                path,
                device,
                inode,
            })) => {
                if matches!(link, hull_core::ReviewLink::Url { .. }) {
                    self.set_review_link_notice(decision, link, ReviewLinkNoticeKind::CouldNotOpen);
                } else {
                    match reveal_review_file_if_current(
                        &path,
                        device,
                        inode,
                        crate::shortcuts_view::reveal_file_in_file_manager,
                    ) {
                        Ok(()) => self.review_link_notice = None,
                        Err(ReviewFileRevealError::Missing) => self.set_review_link_notice(
                            decision,
                            link,
                            ReviewLinkNoticeKind::FileNotFound,
                        ),
                        Err(ReviewFileRevealError::Changed) => self.set_review_link_notice(
                            decision,
                            link,
                            ReviewLinkNoticeKind::CouldNotOpen,
                        ),
                        Err(ReviewFileRevealError::Launch) => {
                            self.set_review_link_notice(
                                decision,
                                link,
                                ReviewLinkNoticeKind::Retry,
                            );
                        }
                    }
                }
            }
            Ok(Some(hull_runtime::ReviewLinkActivation::Unavailable(reason))) => {
                let kind = match reason {
                    hull_runtime::ReviewLinkUnavailableReason::FileNotFound => {
                        ReviewLinkNoticeKind::FileNotFound
                    }
                    hull_runtime::ReviewLinkUnavailableReason::OutsideProject => {
                        ReviewLinkNoticeKind::OutsideProject
                    }
                    hull_runtime::ReviewLinkUnavailableReason::CouldNotOpen => {
                        ReviewLinkNoticeKind::CouldNotOpen
                    }
                };
                self.set_review_link_notice(decision, link, kind);
            }
            Ok(None) => {
                self.set_review_link_notice(decision, link, ReviewLinkNoticeKind::CouldNotOpen);
            }
            Err(_) => {
                self.set_review_link_notice(decision, link, ReviewLinkNoticeKind::Retry);
            }
        }
        cx.notify();
    }

    fn set_review_link_notice(
        &mut self,
        decision: DecisionId,
        link: hull_core::ReviewLink,
        kind: ReviewLinkNoticeKind,
    ) {
        self.review_link_notice = Some(ReviewLinkNotice {
            decision,
            link,
            kind,
        });
    }

    #[cfg(test)]
    pub(crate) fn complete_review_link_activation_for_test(
        &mut self,
        request_id: u64,
        decision: DecisionId,
        link: hull_core::ReviewLink,
        result: Result<
            Option<hull_runtime::ReviewLinkActivation>,
            crate::shell::runtime_data::ProjectLoadError,
        >,
        cx: &mut Context<Self>,
    ) {
        self.complete_review_link_activation(request_id, decision, link, result, cx);
    }

    fn review_link_display(link: &hull_core::ReviewLink) -> (&'static str, String) {
        let (kind, target) = match link {
            hull_core::ReviewLink::Url { target, .. } => {
                ("URL", Self::review_url_confirmation_copy(target).0)
            }
            hull_core::ReviewLink::ProjectFile { target, .. } => {
                ("Project file", Self::short_project_path(target.as_str()))
            }
            hull_core::ReviewLink::Artifact { target, .. } => (
                "Artifact",
                Self::review_file_name(target.path.as_str()).to_owned(),
            ),
        };
        (kind, Self::safe_reference_text(&target))
    }

    pub(super) fn review_file_name(path: &str) -> &str {
        path.rsplit('/')
            .find(|component| !component.is_empty())
            .unwrap_or(path)
    }

    fn short_project_path(path: &str) -> String {
        let components = path
            .split('/')
            .filter(|component| !component.is_empty())
            .collect::<Vec<_>>();
        if components.len() <= 2 {
            return components.join("/");
        }
        format!(
            "…/{}/{}",
            components[components.len() - 2],
            components[components.len() - 1]
        )
    }

    fn review_url_confirmation_copy(target: &str) -> (String, String) {
        let full_destination = Self::safe_reference_text(target);
        let destination = url::Url::parse(target)
            .ok()
            .and_then(|url| {
                let host = url.host_str()?;
                let authority = url
                    .port()
                    .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
                Some(format!("{authority}{}", url.path()))
            })
            .unwrap_or_else(|| full_destination.clone());
        (Self::safe_reference_text(&destination), full_destination)
    }

    pub(super) fn safe_reference_text(text: &str) -> String {
        text.chars()
            .filter(|character| {
                !character.is_control()
                    && !matches!(
                        *character,
                        '\u{061c}'
                            | '\u{200e}'
                            | '\u{200f}'
                            | '\u{202a}'..='\u{202e}'
                            | '\u{2066}'..='\u{2069}'
                    )
            })
            .collect()
    }
}

#[cfg(test)]
mod review_link_display_tests {
    use super::DecisionsView;
    use hull_core::{ArtifactRef, ContentHash, ProjectRelativePath, ReviewLink};

    #[gpui::test]
    #[allow(clippy::too_many_lines)] // Keep the mounted wide-to-narrow activation race in one end-to-end proof.
    fn url_requires_confirmation_and_late_result_after_resize_is_discarded(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use crate::shell::runtime_data::RuntimeProjectData;
        use gpui::{px, size};
        use hull_core::{CommandId, ProjectId, ReviewLink, Scope};
        use hull_runtime::{Runtime, RuntimeCommand, Store};

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);

        let root = tempfile::tempdir().expect("test data directory");
        let project = ProjectId::new();
        let runtime = Runtime::new(
            Store::open(root.path().join("wide-review-link.sqlite")).expect("test store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test runtime");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor");
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Wide review-link visibility test".into(),
                root: Some(root.path().to_owned()),
            }))
            .expect("test project");
        let data = RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            "Wide review-link visibility test",
        );
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            DecisionsView::new(
                data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });
        window.simulate_resize(size(px(1280.), px(900.)));

        let (decision, link, opened_url, stale_url) = window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.load_task = None;
                let (mut snapshot, _) = crate::decisions::test_support::fixture();
                snapshot.request.scope = Scope::new(project, None, None).expect("project scope");
                let link = ReviewLink::Url {
                    label: "Review issue".into(),
                    target: "https://example.test/issues/42".into(),
                };
                snapshot.request.review_links = vec![link.clone()];
                let decision = snapshot.request.id;
                view.state.rows = vec![snapshot];
                view.state.authorized_projects = vec![project];
                view.state.status = crate::decisions::InboxStatus::Ready;
                view.state.inbox_count = crate::decisions::InboxCountState::Ready(1);
                assert!(view.state.select(Some(decision)));
                // Wide presentation renders the selected detail without opening
                // the narrow-pane detail state.
                view.detail_open = false;
                (
                    decision,
                    link,
                    "https://example.test/issues/42",
                    "https://example.test/issues/43",
                )
            })
        });

        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert!(!view.detail_open);
                assert!(view.detail_visible);
                view.activate_review_link(project, decision, link.clone(), cx);
            });
        });
        assert_eq!(window.opened_url(), None);
        window.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(
                view.pending_review_url_confirmation
                    .as_ref()
                    .map(|pending| (&pending.decision, &pending.link)),
                Some((&decision, &link))
            );
            assert_eq!(view.review_link_activation_pending, None);
        });
        let url_result = |target: &str| -> Result<
            Option<hull_runtime::ReviewLinkActivation>,
            crate::shell::runtime_data::ProjectLoadError,
        > {
            Ok(Some(hull_runtime::ReviewLinkActivation::ExternalUrl(
                url::Url::parse(target).expect("valid test URL"),
            )))
        };
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.confirm_review_url_confirmation(project, decision, link.clone(), cx);
                let request_id = view.review_link_activation_request_id;
                assert!(view.review_link_activation_is_current(request_id, decision, &link));
                view.complete_review_link_activation(
                    request_id,
                    decision,
                    link.clone(),
                    url_result(opened_url),
                    cx,
                );
            });
        });
        assert_eq!(window.opened_url().as_deref(), Some(opened_url));

        let stale_request_id = window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.review_link_activation_request_id = 2;
                view.review_link_activation_pending = Some((decision, link.clone()));
                2
            })
        });
        window.simulate_resize(size(px(760.), px(600.)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert!(!view.detail_visible);
                assert_eq!(view.review_link_activation_pending, None);
                view.complete_review_link_activation(
                    stale_request_id,
                    decision,
                    link.clone(),
                    url_result(stale_url),
                    cx,
                );
            });
        });
        assert_eq!(window.opened_url().as_deref(), Some(opened_url));
        assert!(window.update(|_, cx| { view.read(cx).review_link_activation_pending.is_none() }));
    }

    #[test]
    fn review_link_display_formats_destinations_and_removes_display_controls() {
        let url = ReviewLink::Url {
            label: "Release notes\u{202e}".into(),
            target: "https://example.test/re\u{202e}leases".into(),
        };
        let file = ReviewLink::ProjectFile {
            label: "Plan".into(),
            target: ProjectRelativePath::new("plans/next.md").expect("valid relative path"),
        };
        let artifact = ReviewLink::Artifact {
            label: "Build".into(),
            target: ArtifactRef {
                path: ProjectRelativePath::new("artifacts/build.zip").expect("valid relative path"),
                content_hash: ContentHash::sha256(b"build"),
                media_type: Some("application/zip".into()),
            },
        };

        assert_eq!(url.display_label(), "Release notes");
        let (_, url_destination) = DecisionsView::review_link_display(&url);
        assert_eq!(url_destination, "example.test/re%E2%80%AEleases");
        assert!(!url_destination.contains('\u{202e}'));
        assert_eq!(
            DecisionsView::review_link_display(&file),
            ("Project file", "plans/next.md".into())
        );
        let (kind, target) = DecisionsView::review_link_display(&artifact);
        assert_eq!(kind, "Artifact");
        assert_eq!(target, "build.zip");
        assert!(!target.contains(&ContentHash::sha256(b"build").to_string()));
    }
}

#[derive(Debug)]
enum ReviewFileRevealError {
    Missing,
    Changed,
    Launch,
}

/// Recheck file identity immediately before dispatch. Finder can still resolve a replacement after dispatch.
fn reveal_review_file_if_current(
    path: &std::path::Path,
    device: u64,
    inode: u64,
    dispatch: impl FnOnce(&std::path::Path) -> Result<(), String>,
) -> Result<(), ReviewFileRevealError> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ReviewFileRevealError::Missing);
        }
        Err(_) => return Err(ReviewFileRevealError::Changed),
    };
    if !metadata.is_file() || !review_file_identity_matches(&metadata, device, inode) {
        return Err(ReviewFileRevealError::Changed);
    }
    dispatch(path).map_err(|_| ReviewFileRevealError::Launch)
}

#[cfg(unix)]
fn review_file_identity_matches(metadata: &std::fs::Metadata, device: u64, inode: u64) -> bool {
    use std::os::unix::fs::MetadataExt;

    metadata.dev() == device && metadata.ino() == inode
}

#[cfg(not(unix))]
fn review_file_identity_matches(_metadata: &std::fs::Metadata, _device: u64, _inode: u64) -> bool {
    false
}

#[cfg(all(test, unix))]
mod review_file_reveal_tests {
    use super::{ReviewFileRevealError, reveal_review_file_if_current};
    use std::{fs, os::unix::fs::MetadataExt};

    #[test]
    fn changed_review_file_identity_suppresses_finder_dispatch() {
        let directory = tempfile::tempdir().expect("temporary review file directory");
        let path = directory.path().join("review.txt");
        let replacement = directory.path().join("replacement.txt");
        fs::write(&path, b"target bytes are never read").expect("create original file");
        fs::write(&replacement, b"replacement bytes are never read")
            .expect("create replacement file");

        let original = fs::File::open(&path)
            .expect("open original for metadata only")
            .metadata()
            .expect("read original metadata");
        let replacement_metadata = fs::File::open(&replacement)
            .expect("open replacement for metadata only")
            .metadata()
            .expect("read replacement metadata");
        assert_ne!(
            (original.dev(), original.ino()),
            (replacement_metadata.dev(), replacement_metadata.ino())
        );

        fs::remove_file(&path).expect("remove original path");
        fs::rename(&replacement, &path).expect("replace original path");
        let mut dispatched = false;
        let result =
            reveal_review_file_if_current(&path, original.dev() as u64, original.ino(), |_| {
                dispatched = true;
                Ok(())
            });

        assert!(matches!(result, Err(ReviewFileRevealError::Changed)));
        assert!(
            !dispatched,
            "Finder dispatch must be suppressed on identity mismatch"
        );
    }
}
