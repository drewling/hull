use super::*;
use crate::components::{empty_state, error_state, loading_state};
use crate::theme::{
    CHAT_COLUMN_MAX_WIDTH, CONTROL_HEIGHT, ICON_SIZE_SM, INBOX_REVIEW_LINK_KIND_WIDTH, spacing,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable, kbd::Kbd};

impl DecisionsView {
    pub(super) fn list_load_message(&self) -> Option<&'static str> {
        match self.state.status {
            InboxStatus::Failed if !self.state.rows.is_empty() => {
                Some("Could not refresh Inbox. Showing your last loaded items.")
            }
            InboxStatus::Failed => Some("Could not load Inbox"),
            InboxStatus::Disconnected => Some("Inbox connection stopped"),
            InboxStatus::Loading | InboxStatus::Ready => None,
        }
    }

    pub(super) fn render_decision_row(
        &self,
        id: DecisionId,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let snapshot = self.state.rows.iter().find(|row| row.request.id == id)?;
        let request = &snapshot.request;
        let requester = seat_name(
            request.scope.project(),
            request.origin.requester,
            &self.state.seat_names,
        );
        let summary = request.blocked.summary.trim();
        let subtitle = if summary.is_empty() {
            requester.to_owned()
        } else {
            format!("{requester} · {summary}")
        };
        let answered = self.state.filter == DecisionInboxFilter::Answered;
        let age = crate::format::relative_age_since(request.created_at);
        let selected = self.state.selected == Some(id);
        let mut row = HullRow::new(("decision", index), theme)
            .selected(selected)
            .accessibility_label(request.question.clone())
            .tooltip(request.question.clone())
            .w_full()
            .min_h(px(INBOX_DECISION_ROW_HEIGHT))
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .justify_center()
            .gap_1()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .text_size(px(BODY_SIZE))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if answered {
                                theme.text_muted
                            } else {
                                theme.text
                            })
                            .child(request.question.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .ml(px(spacing::SM))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_faint)
                            .child(age),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(div().flex_1().min_w_0().truncate().child(subtitle)),
            );
        if selected {
            row = row.track_focus(&self.row_focus_handle).focusable();
        }
        row = row.on_click(cx.listener(move |this, _, window, cx| {
            this.select(id, window, cx);
        }));
        Some(row.into_any_element())
    }

    pub(super) fn render_list(
        &self,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = *theme;
        let mut list = div()
            .w(px(INBOX_LIST_WIDTH))
            .min_w(px(INBOX_LIST_MIN_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border);
        list = self.render_list_status(list, &theme, cx);
        if self.state.skeleton_visible(Instant::now()) {
            for _ in 0..3 {
                list = list.child(
                    div().h(px(INBOX_SKELETON_ROW_HEIGHT)).p_3().child(
                        div()
                            .h(px(INBOX_SKELETON_LINE_HEIGHT))
                            .w_full()
                            .bg(theme.hover),
                    ),
                );
            }
        } else if self.state.status == InboxStatus::Loading {
            list = list.child(loading_state("Loading questions…", &theme));
        } else if self.state.visible_rows().next().is_none()
            && self.state.status == InboxStatus::Ready
        {
            let guidance = match self.state.filter {
                DecisionInboxFilter::WaitingOnYou => "Questions routed to you will appear here.",
                DecisionInboxFilter::InProgressElsewhere => {
                    "Questions your teammates are handling will appear here."
                }
                DecisionInboxFilter::Answered => "Completed decisions will appear here.",
            };
            list = list.child(div().p_6().child(empty_state(
                IconName::Inbox,
                self.state.empty_message(),
                guidance,
                &theme,
            )));
        } else {
            let mut entries = Vec::new();
            for (name, ids) in self.grouped_visible_ids() {
                entries.push((Some(name), None));
                entries.extend(ids.into_iter().map(|id| (None, Some(id))));
            }
            let mut rows = Vec::with_capacity(entries.len());
            for (index, (header, decision)) in entries.into_iter().enumerate() {
                if let Some(name) = header {
                    rows.push(
                        div()
                            .id(("decision-project", index))
                            .h(px(LIST_ROW_HEIGHT))
                            .px_3()
                            .pt_2()
                            .text_size(px(META_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(name)
                            .into_any_element(),
                    );
                    continue;
                }
                let Some(id) = decision else { continue };
                if let Some(row) = self.render_decision_row(id, index, &theme, cx) {
                    rows.push(row);
                }
            }
            let scroll_list = div()
                .id("inbox-list")
                .flex_1()
                .overflow_y_scroll()
                .children(rows);
            list = list.child(scroll_list);
            if window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT) {
                list = list.child(
                    div()
                        .id("inbox-compact-keyboard-hint")
                        .flex_shrink_0()
                        .px_3()
                        .py_2()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(inbox_keyboard_hint(self, cx)),
                );
            }
        }
        if self.state.next.is_some() {
            list = list.child(
                Button::new("more-decisions")
                    .label("Load more")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.reload(true, cx))),
            );
        }
        list
    }

    fn render_list_status(
        &self,
        mut list: gpui::Div,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let message = self.list_load_message();
        if let Some(message) = message {
            list = list.child(error_state(
                "retry-inbox-load",
                message,
                false,
                cx.listener(|this, _, _, cx| this.reload(false, cx)),
                theme,
            ));
            if let Some(error) = self.state.error.as_ref() {
                list = list.child(
                    div()
                        .px_3()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(error.clone()),
                );
            }
        }
        list
    }

    pub(super) fn render_detail(
        &self,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let has_visible_rows = self.state.visible_rows().next().is_some();
        let no_decision_selected = self.state.selected().is_none() && self.state.selected.is_none();
        let detail_hint = if no_decision_selected
            && self.state.status == InboxStatus::Ready
            && has_visible_rows
        {
            Some("Select a question to see its details.")
        } else if no_decision_selected
            && self.state.status == InboxStatus::Ready
            && !has_visible_rows
        {
            Some("When a question needs your attention, its details will appear here.")
        } else {
            None
        };
        let mut content = div()
            .id("inbox-detail-content")
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when_some(detail_hint, |content, message| {
                content.flex_1().min_h_0().justify_center().child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .text_center()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(message),
                )
            });
        if let Some(snapshot) = self.state.selected().cloned() {
            content = self.render_selected_detail(content, &snapshot, window, theme, cx);
        } else if self.state.selected.is_some()
            && self.state.direct_detail_id() == self.state.selected
            && self.direct_decision_loading == self.state.selected
        {
            content = content.child(
                div()
                    .id("inbox-direct-detail-loading")
                    .child(loading_state("Loading decision…", theme)),
            );
        }
        content = self.render_detail_status(content, theme, cx);
        content = content.child(self.render_loop_stop_retry(theme, cx));
        let body = div()
            .id("decision-detail-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .p_6()
            .pb(px(spacing::XL))
            .flex()
            .flex_col()
            .items_start()
            .child(content);
        let detail = div()
            .id("decision-detail")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(body);
        if self.state.can_answer() {
            detail.child(self.render_answer_footer(window, theme, cx))
        } else {
            detail
        }
    }

    fn render_selected_detail(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let request = &snapshot.request;
        let requester = seat_name(
            request.scope.project(),
            request.origin.requester,
            &self.state.seat_names,
        );
        let project = self
            .state
            .project_names
            .get(&request.scope.project())
            .map_or("Unknown project", String::as_str);
        let blocking = if request.blocked.count == 0 {
            "Doesn't block other work".to_owned()
        } else {
            format!("Blocks {} tasks", request.blocked.count)
        };
        content = content
            .child(
                div()
                    .w_full()
                    .text_size(px(TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(request.question.clone()),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!("{requester} · {project} · {blocking}")),
            );
        if !request.blocked.summary.trim().is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(BODY_SIZE))
                    .child(request.blocked.summary.clone()),
            );
        }
        for item in &request.blocked.items {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .child(item.summary.clone()),
            );
        }
        for evidence in &request.evidence {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Evidence: {}",
                        Self::review_file_name(evidence.path.as_str())
                    )),
            );
        }
        if !request.review_links.is_empty() {
            content = content.child(self.render_review_links(
                &request.review_links,
                request.scope.project(),
                request.id,
                theme,
                cx,
            ));
        }
        if let Some(banner) = self.notices.banner() {
            content = content.child(
                div()
                    .w_full()
                    .text_color(theme.status_waiting)
                    .child(banner),
            );
        }
        if let Some(status) = &self.state.answer_status {
            content = content.child(self.render_answer_status(status, theme, cx));
        }
        self.render_answers(content, snapshot, window, theme, cx)
    }

    fn render_review_links(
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

    fn review_file_name(path: &str) -> &str {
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

    fn safe_reference_text(text: &str) -> String {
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

    fn render_answer_status(
        &self,
        status: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let row = div().w_full().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(status.to_owned()),
        );
        if self.state.can_retry_answer() || self.state.answer_retry_in_flight {
            let retry_label = if self.state.answer_retry_in_flight {
                "Retrying…".to_owned()
            } else {
                cx.try_global::<crate::keymap::KeymapState>()
                    .and_then(|keymap| {
                        crate::keymap::display_state_chord(
                            crate::keymap::ActionId::RetryInbox,
                            keymap,
                        )
                    })
                    .map_or_else(
                        || "Retry".to_owned(),
                        |shortcut| format!("Retry ({shortcut})"),
                    )
            };
            row.child(
                Button::new("retry-inbox-inline")
                    .label(retry_label)
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            )
        } else {
            row
        }
    }

    fn render_answers(
        &self,
        content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut content = content;
        if self.state.can_answer() {
            content = self.render_answer_entry(content, snapshot, window, theme, cx);
        }
        if let Some(input) = self.confirmation.clone() {
            content = self.render_confirmation(content, input, window, theme, cx);
        }
        content
    }

    fn render_answer_entry(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let request = &snapshot.request;
        content = self.render_answer_choices(content, request, window, theme, cx);
        if !answer_choices(request, &self.state.draft).is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .mt(px(spacing::LG))
                    .mb(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("Or answer yourself"),
            );
        }
        content = content.child(
            div()
                .id("inbox-answer-editor-events")
                .w_full()
                .capture_key_down(cx.listener(|this, event, window, cx| {
                    if this.handle_inbox_editor_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Textarea::new(&self.editor)
                        .w_full()
                        .aria_label("Your answer")
                        .h(px(INBOX_ANSWER_INPUT_HEIGHT)),
                ),
        );
        content = Self::render_action_artifacts(content, request, theme);
        content
    }

    fn render_action_artifacts(
        mut content: gpui::Stateful<gpui::Div>,
        request: &hull_core::DecisionRequest,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        for option in &request.response_options {
            if let Some(action) = &option.action {
                content = content.child(
                    div()
                        .w_full()
                        .p_3()
                        .bg(theme.surface)
                        .text_size(px(META_SIZE))
                        .child(format!(
                            "Exact action: {}\nSource: {}",
                            Self::safe_reference_text(Self::review_file_name(
                                action.artifact.path.as_str()
                            )),
                            Self::safe_reference_text(Self::review_file_name(
                                action.source_revision.path.as_str()
                            )),
                        )),
                );
            }
        }
        content
    }

    fn render_answer_choices(
        &self,
        content: gpui::Stateful<gpui::Div>,
        request: &hull_core::DecisionRequest,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let choices = answer_choices(request, "");
        if choices.is_empty() {
            return content;
        }
        let decision_id = request.id;
        let active = self.choice_focus_handle.is_focused(window);
        let selected_index = self
            .choice_selection
            .filter(|(id, _)| *id == decision_id)
            .map_or(0, |(_, index)| index.min(choices.len() - 1));
        let has_selection = self
            .choice_selection
            .is_some_and(|(id, index)| id == decision_id && index < choices.len());
        let choice_count = choices.len();
        let rows = choices
            .into_iter()
            .enumerate()
            .map(|(index, (_, _, label))| {
                let selected =
                    (has_selection || active || choice_count == 1) && selected_index == index;
                let keyboard_focused = active && selected_index == index;
                let mut row = HullRow::new(("answer-choice", index), theme)
                    .selected(selected)
                    .keyboard_focused(keyboard_focused)
                    .accessibility_label(label.clone())
                    .min_h(px(CONTROL_HEIGHT))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(selected, |row| row.bg(theme.choice_selected))
                    .when(index + 1 < choice_count, |row| {
                        row.border_b_1().border_color(theme.border)
                    })
                    .child(
                        div()
                            .w(px(ICON_SIZE_SM))
                            .h(px(ICON_SIZE_SM))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected && has_selection, |slot| {
                                slot.child(
                                    Icon::new(IconName::Check)
                                        .size(px(ICON_SIZE_SM))
                                        .text_color(theme.accent),
                                )
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_answer_choice(decision_id, index, window, cx);
                    }));
                if index < 2 {
                    let key = (index + 1).to_string();
                    let hint = gpui::Keystroke::parse(&key).map_or_else(
                        |_| div().child(key.clone()).into_any_element(),
                        |stroke| Kbd::new(stroke).into_any_element(),
                    );
                    row = row.child(hint);
                }
                row.into_any_element()
            })
            .collect::<Vec<_>>();
        content.child(
            div()
                .id("inbox-answer-choices")
                .w_full()
                .track_focus(&self.choice_focus_handle)
                .focusable()
                .tab_stop(true)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .mt(px(spacing::LG))
                        .mb(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("Choose an answer"),
                )
                .children(rows),
        )
    }

    pub(super) fn select_answer_choice(
        &mut self,
        decision: DecisionId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self
            .state
            .selected()
            .filter(|row| row.request.id == decision)
        else {
            return;
        };
        if !self.state.can_answer() || index >= answer_choices(&snapshot.request, "").len() {
            return;
        }
        self.choice_selection = Some((decision, index));
        self.choice_focus_handle.focus(window, cx);
        cx.notify();
    }

    fn render_answer_footer(
        &self,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let choice_selected = self.choice_selection.is_some_and(|(decision, index)| {
            self.state.selected().is_some_and(|snapshot| {
                snapshot.request.id == decision
                    && index < answer_choices(&snapshot.request, "").len()
            })
        });
        let can_answer = self.state.selected().is_some_and(|snapshot| {
            super::footer_can_answer(&snapshot.request, &self.state.draft, choice_selected)
        });
        let answer_tooltip = if can_answer {
            inbox_action_tooltip(crate::keymap::ActionId::AnswerInbox, "⌘↵", cx)
        } else {
            "Choose an answer first".to_owned()
        };
        let answer_disabled = !can_answer || self.state.answer_in_flight;
        div()
            .w_full()
            .flex_shrink_0()
            .px_6()
            .py_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .child(
                div()
                    .id("inbox-keyboard-hint")
                    .flex_1()
                    .min_w_0()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(inbox_keyboard_hint(self, cx)),
            )
            .child(
                Button::new("snooze-decision-footer")
                    .label(inbox_action_label(
                        crate::keymap::ActionId::SnoozeInbox,
                        "H",
                        "Snooze",
                        cx,
                    ))
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, window, cx| this.snooze_selected(window, cx))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(self.state.can_answer(), |actions| {
                        actions.child(self.render_answer_voice_controls(window, theme, cx))
                    })
                    .child(
                        div()
                            .id("answer-decision-tooltip")
                            .tooltip(move |window, cx| {
                                Tooltip::new(answer_tooltip.clone()).build(window, cx)
                            })
                            .child(
                                Button::new("answer-decision-footer")
                                    .label("Answer")
                                    .small()
                                    .primary()
                                    .when(answer_disabled, |button| {
                                        button
                                            .outline()
                                            .bg(theme.disabled_surface)
                                            .border_color(theme.disabled_border)
                                            .text_color(theme.disabled_text)
                                    })
                                    .disabled(answer_disabled)
                                    .on_click(cx.listener(|this, _, _, cx| this.answer_footer(cx))),
                            ),
                    ),
            )
    }

    fn render_confirmation(
        &self,
        content: gpui::Stateful<gpui::Div>,
        input: AnswerDecisionInput,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        content.child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .child("Approve this exact action? This permits the action shown above.")
                .child(
                    div()
                        .id("approval-confirmation-controls")
                        .flex()
                        .gap_2()
                        .track_focus(&self.confirmation_group_focus)
                        .tab_group()
                        .tab_stop(false)
                        .child(crate::theme::focus_ring(
                            Button::new("cancel-approval")
                                .label("Cancel")
                                .small()
                                .tab_stop(false)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_confirmation(window, cx);
                                })),
                            &self.confirmation_cancel_focus,
                            window,
                            theme,
                        ))
                        .child(crate::theme::focus_ring(
                            Button::new("confirm-approval")
                                .label("Approve exact action")
                                .small()
                                .tab_stop(false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.begin_submission(input.clone(), cx);
                                })),
                            &self.confirmation_confirm_focus,
                            window,
                            theme,
                        )),
                ),
        )
    }

    fn render_detail_status(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        for event in &self.history {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(event.clone()),
            );
        }
        if let Some(error) = self.notices.error.as_ref() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(error.clone()),
            );
        }
        if self.state.error.is_some()
            || self.notices.error.is_some()
            || (self.can_retry_selected() && !self.state.can_retry_answer())
        {
            content = content.child(
                Button::new("retry-inbox")
                    .label("Retry")
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            );
        }
        content
    }
}

fn inbox_keyboard_hint(view: &DecisionsView, cx: &Context<DecisionsView>) -> String {
    inbox_keyboard_hint_for(
        cx.try_global::<crate::keymap::KeymapState>(),
        view.can_retry_selected(),
    )
}

fn inbox_keyboard_hint_for(
    keymap: Option<&crate::keymap::KeymapState>,
    retry_available: bool,
) -> String {
    use crate::keymap::{ActionId, display_state_chord};

    let chord = |action: ActionId, fallback: &str| match keymap {
        Some(state) => display_state_chord(action, state),
        None => Some(fallback.to_owned()),
    };
    let next = chord(ActionId::NextInbox, "J");
    let previous = chord(ActionId::PreviousInbox, "K");
    let mut hints = Vec::new();
    match (next, previous) {
        (Some(next), Some(previous)) => hints.push(format!("{next}/{previous} move")),
        (Some(chord), None) | (None, Some(chord)) => hints.push(format!("{chord} move")),
        (None, None) => hints.push("Move between questions".to_owned()),
    }
    if let Some(action) = chord(ActionId::SnoozeInbox, "H") {
        hints.push(format!("{action} snooze"));
    }
    if retry_available {
        hints.extend(chord(ActionId::RetryInbox, "R").map(|action| format!("{action} retry")));
    }
    hints.join(" · ")
}

fn inbox_action_tooltip(
    action: crate::keymap::ActionId,
    fallback: &str,
    cx: &Context<DecisionsView>,
) -> String {
    inbox_shortcut_label(
        cx.try_global::<crate::keymap::KeymapState>(),
        action,
        fallback,
        "Answer",
    )
}

fn inbox_action_label(
    action: crate::keymap::ActionId,
    fallback: &str,
    label: &str,
    cx: &Context<DecisionsView>,
) -> String {
    inbox_shortcut_label(
        cx.try_global::<crate::keymap::KeymapState>(),
        action,
        fallback,
        label,
    )
}

fn inbox_shortcut_label(
    keymap: Option<&crate::keymap::KeymapState>,
    action: crate::keymap::ActionId,
    fallback: &str,
    label: &str,
) -> String {
    let chord = match keymap {
        Some(state) => crate::keymap::display_state_chord(action, state),
        None => Some(fallback.to_owned()),
    };
    chord.map_or_else(|| label.to_owned(), |chord| format!("{label} · {chord}"))
}

pub(super) fn handle_choice_key(
    this: &mut DecisionsView,
    event: &gpui::KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<DecisionsView>,
) -> bool {
    if event.is_held
        || event.keystroke.modifiers.platform
        || event.keystroke.modifiers.control
        || event.keystroke.modifiers.alt
        || event.keystroke.modifiers.shift
        || this.editor.read(cx).focus_handle(cx).is_focused(window)
    {
        return false;
    }
    let Some(snapshot) = this.state.selected() else {
        return false;
    };
    let decision_id = snapshot.request.id;
    let choices = answer_choices(&snapshot.request, "");
    if choices.is_empty() {
        return false;
    }
    let current = this
        .choice_selection
        .filter(|(id, _)| *id == decision_id)
        .map_or(0, |(_, index)| index.min(choices.len() - 1));
    match event.keystroke.key.to_ascii_lowercase().as_str() {
        "1" | "2" => {
            let index = event
                .keystroke
                .key
                .parse::<usize>()
                .unwrap_or(0)
                .saturating_sub(1);
            if index < choices.len() {
                this.choice_selection = Some((decision_id, index));
                this.choice_focus_handle.focus(window, cx);
                cx.notify();
                window.prevent_default();
                true
            } else {
                false
            }
        }
        "j" | "down" => {
            this.choice_selection = Some((decision_id, (current + 1) % choices.len()));
            this.choice_focus_handle.focus(window, cx);
            cx.notify();
            window.prevent_default();
            true
        }
        "k" | "up" => {
            this.choice_selection = Some((
                decision_id,
                if current == 0 {
                    choices.len() - 1
                } else {
                    current - 1
                },
            ));
            this.choice_focus_handle.focus(window, cx);
            cx.notify();
            window.prevent_default();
            true
        }
        "enter" => {
            let (option, payload, _) = choices[current].clone();
            this.choose(option, payload, false, cx);
            window.prevent_default();
            true
        }
        _ => false,
    }
}

pub(super) fn answer_choices(
    request: &hull_core::DecisionRequest,
    draft: &str,
) -> Vec<(DecisionOptionId, DecisionResponsePayload, String)> {
    request
        .response_options
        .iter()
        .flat_map(|option| {
            option_payloads(option, draft)
                .into_iter()
                .map(|payload| {
                    (
                        option.id,
                        payload.clone(),
                        super::presentation::option_button_label(&option.label, &payload),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(super) fn value_label(value: &DecisionValue) -> String {
    match value {
        DecisionValue::Text(text) => text.clone(),
        DecisionValue::Count(count) => count.to_string(),
        DecisionValue::Scope(scope) => format!("{}", scope.project()),
    }
}

#[cfg(test)]
mod inbox_shortcut_hint_tests {
    use super::{inbox_keyboard_hint_for, inbox_shortcut_label};
    use crate::keymap::{ActionId, KeymapState};

    #[test]
    fn inbox_hints_follow_custom_bindings_and_omit_unbound_actions() {
        let directory = tempfile::tempdir().expect("temporary keymap directory");
        let mut keymap = KeymapState::with_path(directory.path().join("keymap.json"));
        keymap
            .set(ActionId::NextInbox, Some("n".to_owned()))
            .expect("customize Next");
        keymap
            .set(ActionId::PreviousInbox, None)
            .expect("unbind Previous");
        keymap
            .set(ActionId::SnoozeInbox, None)
            .expect("unbind Snooze");
        keymap
            .set(ActionId::AcceptInbox, Some("a".to_owned()))
            .expect("customize Accept");
        keymap
            .set(ActionId::RetryInbox, None)
            .expect("unbind Retry");

        let hint = inbox_keyboard_hint_for(Some(&keymap), true);
        assert_eq!(hint, "N move");
        assert_eq!(inbox_keyboard_hint_for(None, false), "J/K move · H snooze");
        keymap
            .set(ActionId::AnswerInbox, Some("secondary-shift-a".to_owned()))
            .expect("customize Answer");
        let answer_chord = crate::keymap::display_state_chord(ActionId::AnswerInbox, &keymap)
            .expect("custom Answer binding is displayed");
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::AnswerInbox, "⌘↵", "Answer"),
            format!("Answer · {answer_chord}")
        );
        assert_eq!(
            inbox_shortcut_label(None, ActionId::AnswerInbox, "⌘↵", "Answer"),
            "Answer · ⌘↵"
        );
        keymap
            .set(ActionId::AnswerInbox, None)
            .expect("unbind Answer");
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::AnswerInbox, "⌘↵", "Answer"),
            "Answer"
        );
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::SnoozeInbox, "H", "Snooze"),
            "Snooze"
        );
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
                let (mut snapshot, _) = crate::decisions::tests::fixture();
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
