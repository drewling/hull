use super::*;
use crate::components::{empty_state, error_state, loading_state};
use crate::theme::{CHAT_COLUMN_MAX_WIDTH, CONTROL_HEIGHT, spacing};
use gpui::{InteractiveElement, StatefulInteractiveElement};
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, kbd::Kbd};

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
        let suggested = snapshot.model_proposal.as_ref().and_then(|proposal| {
            let current = matches!(proposal.status, ModelProposalStatus::Proposed)
                && proposal.request_revision == request.revision;
            let ModelProposalContent::Suggested(answer) = &proposal.content else {
                return None;
            };
            let options = &request.response_options;
            let option = options.iter().find(|option| option.id == answer.option);
            current.then(|| option.map_or("Suggested", |o| o.label.as_str()).to_owned())
        });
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
                    .child(div().flex_1().min_w_0().truncate().child(subtitle))
                    .when_some(suggested, |line, label| {
                        line.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(160.))
                                .truncate()
                                .ml(px(spacing::SM))
                                .px_1()
                                .rounded(px(CONTROL_RADIUS))
                                .border_1()
                                .border_color(theme.accent)
                                .text_size(px(LABEL_SIZE))
                                .text_color(theme.accent)
                                .child(format!("✦ {label}")),
                        )
                    }),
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
                entries.push((Some((name, ids.len())), None));
                entries.extend(ids.into_iter().map(|id| (None, Some(id))));
            }
            let mut rows = Vec::with_capacity(entries.len());
            for (index, (header, decision)) in entries.into_iter().enumerate() {
                if let Some((name, count)) = header {
                    rows.push(
                        div()
                            .id(("decision-project", index))
                            .h(px(LIST_ROW_HEIGHT))
                            .px_3()
                            .pt_2()
                            .text_size(px(META_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(format!("{name}  {count}"))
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
        let mut content = div()
            .id("inbox-detail-content")
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .flex()
            .flex_col()
            .gap(px(spacing::SM));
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
                        "Evidence: {} · {}",
                        evidence.path, evidence.content_hash
                    )),
            );
        }
        if !request.review_links.is_empty() {
            content = content.child(Self::render_review_links(
                &request.review_links,
                request.scope.project(),
                request.id,
                theme,
                cx,
            ));
        }
        if self.review_link_activation_pending == Some(request.id) {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Checking current review link…"),
            );
        }
        if let Some((_, preview)) = self
            .review_link_preview
            .as_ref()
            .filter(|(decision, _)| *decision == request.id)
        {
            content = content.child(Self::render_review_link_preview(preview, theme, cx));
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
                let label = Self::safe_reference_text(&link.display_label());
                let tooltip = format!("{kind}: {label} · {target}");
                let accessibility_label = format!("Open {kind}: {label}");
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
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(kind),
                    )
                    .child(
                        div()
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
                            ),
                    );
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
            }))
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
        let request_id = self.review_link_activation_request_id;
        self.review_link_activation_pending = Some(decision);
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = data
                .authorized_review_link_activation(projects, project, decision, link)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.complete_review_link_activation(request_id, decision, result, cx);
            });
        })
        .detach();
    }

    fn complete_review_link_activation(
        &mut self,
        request_id: u64,
        decision: DecisionId,
        result: Result<
            Option<hull_runtime::ReviewLinkActivation>,
            crate::shell::runtime_data::ProjectLoadError,
        >,
        cx: &mut Context<Self>,
    ) {
        if !self.review_link_activation_is_current(request_id, decision) {
            return;
        }
        self.review_link_activation_pending = None;
        match result {
            Ok(Some(hull_runtime::ReviewLinkActivation::ExternalUrl(url))) => {
                if self.state.selected == Some(decision) {
                    self.notices.error = None;
                    cx.open_url(url.as_str());
                }
            }
            Ok(Some(hull_runtime::ReviewLinkActivation::FilePreview {
                label,
                file_name,
                media_type,
                content,
            })) => {
                if self.state.selected == Some(decision) {
                    self.review_link_preview = Some((
                        decision,
                        Self::review_link_preview_from_payload(
                            &label,
                            &file_name,
                            media_type.as_deref(),
                            content,
                        ),
                    ));
                }
            }
            Ok(None) => {
                if self.state.selected == Some(decision) {
                    self.notices.error = Some(
                        "Couldn't open this review link. It may be unavailable, unsafe, or out of date. Refresh the decision and try again."
                            .to_owned(),
                    );
                }
            }
            Err(_) => {
                if self.state.selected == Some(decision) {
                    self.notices.error = Some(
                        "Couldn't verify this review link. Retry before opening it.".to_owned(),
                    );
                }
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn complete_review_link_activation_for_test(
        &mut self,
        request_id: u64,
        decision: DecisionId,
        result: Result<
            Option<hull_runtime::ReviewLinkActivation>,
            crate::shell::runtime_data::ProjectLoadError,
        >,
        cx: &mut Context<Self>,
    ) {
        self.complete_review_link_activation(request_id, decision, result, cx);
    }

    fn render_review_link_preview(
        preview: &ReviewLinkPreview,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (label, file_name, media_type) = match preview {
            ReviewLinkPreview::Text {
                label,
                file_name,
                media_type,
                ..
            }
            | ReviewLinkPreview::Binary {
                label,
                file_name,
                media_type,
            } => (label, file_name, media_type),
        };
        let label = if label.is_empty() {
            "File preview"
        } else {
            label.as_str()
        };
        let file_name = if file_name.is_empty() {
            "Unnamed file"
        } else {
            file_name.as_str()
        };
        let metadata = media_type.as_deref().map_or_else(
            || file_name.to_owned(),
            |media_type| format!("{file_name} · {media_type}"),
        );
        let mut panel = div()
            .id("review-link-preview")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .p_3()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(label.to_owned()),
                    )
                    .child(
                        Button::new("close-review-link-preview")
                            .label("Close preview")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.review_link_preview = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(metadata),
            );
        panel = match preview {
            ReviewLinkPreview::Text { content, .. } => panel.child(
                div()
                    .id("review-link-preview-content")
                    .w_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .font_family("monospace")
                    .text_size(px(META_SIZE))
                    .child(content.clone()),
            ),
            ReviewLinkPreview::Binary { .. } => panel.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("This file is not UTF-8 text, so it cannot be previewed here."),
            ),
        };
        panel
    }

    fn review_link_display(link: &hull_core::ReviewLink) -> (&'static str, String) {
        let (kind, target) = match link {
            hull_core::ReviewLink::Url { target, .. } => ("URL", target.clone()),
            hull_core::ReviewLink::ProjectFile { target, .. } => {
                ("Project file", target.as_str().to_owned())
            }
            hull_core::ReviewLink::Artifact { target, .. } => (
                "Artifact",
                format!("{} · {}", target.path, target.content_hash),
            ),
        };
        (kind, Self::safe_reference_text(&target))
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

    fn safe_preview_text(text: &str) -> String {
        use std::fmt::Write as _;

        let mut safe = String::with_capacity(text.len());
        for character in text.chars() {
            if matches!(character, '\n' | '\r' | '\t') {
                safe.push(character);
            } else if character.is_control()
                || matches!(
                    character,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
            {
                let _ = write!(safe, "\\u{{{:04X}}}", character as u32);
            } else {
                safe.push(character);
            }
        }
        safe
    }

    fn review_link_payload_is_binary(content: &[u8], media_type: Option<&str>) -> bool {
        let has_binary_control_bytes = content.iter().any(|byte| {
            matches!(
                *byte,
                0x00..=0x08 | 0x0b..=0x0c | 0x0e..=0x1f | 0x7f
            )
        });
        let media_type = media_type
            .and_then(|value| value.split(';').next())
            .map(str::trim)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let declared_binary = (media_type.starts_with("image/") && media_type != "image/svg+xml")
            || media_type.starts_with("audio/")
            || media_type.starts_with("video/")
            || media_type.starts_with("font/")
            || matches!(
                media_type.as_str(),
                "application/octet-stream"
                    | "application/pdf"
                    | "application/zip"
                    | "application/gzip"
                    | "application/x-7z-compressed"
                    | "application/x-tar"
            );

        has_binary_control_bytes || declared_binary
    }

    fn review_link_preview_from_payload(
        label: &str,
        file_name: &str,
        media_type: Option<&str>,
        content: Vec<u8>,
    ) -> ReviewLinkPreview {
        let label = Self::safe_reference_text(label);
        let file_name = Self::safe_reference_text(file_name);
        let media_type = media_type
            .map(Self::safe_reference_text)
            .filter(|value| !value.is_empty());
        if Self::review_link_payload_is_binary(&content, media_type.as_deref()) {
            return ReviewLinkPreview::Binary {
                label,
                file_name,
                media_type,
            };
        }
        match String::from_utf8(content) {
            Ok(content) => ReviewLinkPreview::Text {
                label,
                file_name,
                media_type,
                content: Self::safe_preview_text(&content),
            },
            Err(_) => ReviewLinkPreview::Binary {
                label,
                file_name,
                media_type,
            },
        }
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
        if self.state.can_retry_answer()
            || self.state.answer_retry_in_flight
            || self.proposal_transition.is_some()
        {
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
                    .disabled(self.state.answer_in_flight || self.proposal_transition_in_flight)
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
        } else {
            content = proposal::render_model_proposal(self, content, snapshot, theme, cx);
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
        content = proposal::render_model_proposal(self, content, snapshot, theme, cx);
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
                            "Exact action: {}\nArtifact: {}\nSource: {}\nRevision: {}",
                            action.artifact.path,
                            action.artifact.content_hash,
                            action.source_revision.path,
                            action.source_revision.content_hash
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
        let choice_count = choices.len();
        let rows = choices
            .into_iter()
            .enumerate()
            .map(|(index, (_, _, label))| {
                let selected = selected_index == index && (active || choice_count == 1);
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
                    .when(index + 1 < choice_count, |row| {
                        row.border_b_1().border_color(theme.border)
                    })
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
            super::footer_can_answer(
                &snapshot.request,
                &self.state.draft,
                self.current_proposal_is_actionable(),
                choice_selected,
            )
        });
        let answer_tooltip = if can_answer {
            inbox_action_tooltip(crate::keymap::ActionId::AnswerInbox, "⌘↵", cx)
        } else {
            "Choose an answer first".to_owned()
        };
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
                                    .disabled(!can_answer || self.state.answer_in_flight)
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
            || (self.can_retry_selected()
                && !self.state.can_retry_answer()
                && self.proposal_transition.is_none())
        {
            content = content.child(
                Button::new("retry-inbox")
                    .label("Retry")
                    .small()
                    .disabled(self.state.answer_in_flight || self.proposal_transition_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            );
        }
        content
    }
}

fn inbox_keyboard_hint(view: &DecisionsView, cx: &Context<DecisionsView>) -> String {
    inbox_keyboard_hint_for(
        cx.try_global::<crate::keymap::KeymapState>(),
        view.current_proposal_is_actionable(),
        view.can_retry_selected(),
    )
}

fn inbox_keyboard_hint_for(
    keymap: Option<&crate::keymap::KeymapState>,
    proposal_actionable: bool,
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
    if proposal_actionable {
        hints
            .extend(chord(ActionId::AcceptInbox, "Enter").map(|action| format!("{action} accept")));
        hints.extend(chord(ActionId::RejectInbox, "X").map(|action| format!("{action} reject")));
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
            .set(ActionId::RejectInbox, None)
            .expect("unbind Reject");
        keymap
            .set(ActionId::RetryInbox, None)
            .expect("unbind Retry");

        let hint = inbox_keyboard_hint_for(Some(&keymap), true, true);
        assert_eq!(hint, "N move · A accept");
        assert_eq!(
            inbox_keyboard_hint_for(None, false, false),
            "J/K move · H snooze"
        );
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
    use super::{DecisionsView, ReviewLinkPreview};
    use hull_core::{ArtifactRef, ContentHash, ProjectRelativePath, ReviewLink};

    #[gpui::test]
    fn late_review_link_result_is_discarded_after_navigation_and_detail_dismissal(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use crate::shell::runtime_data::RuntimeProjectData;
        use hull_core::{CommandId, ProjectId, Scope};
        use hull_runtime::{Runtime, RuntimeCommand, Store};

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);

        let root = tempfile::tempdir().expect("test data directory");
        let project = ProjectId::new();
        let runtime = Runtime::new(
            Store::open(root.path().join("review-link-dismissal.sqlite")).expect("test store"),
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
                name: "Inbox review-link dismissal test".into(),
                root: Some(root.path().to_owned()),
            }))
            .expect("test project");
        let data = RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            "Inbox review-link dismissal test",
        );
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            DecisionsView::new(
                data,
                hull_runtime::DecisionInboxFilter::WaitingOnYou,
                window,
                cx,
            )
        });

        let (decision, other_decision, request_id) = window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.load_task = None;
                let (mut snapshot, _) = crate::decisions::tests::fixture();
                snapshot.request.scope = Scope::new(project, None, None).expect("project scope");
                let decision = snapshot.request.id;
                let (mut other, _) = crate::decisions::tests::fixture();
                other.request.scope = snapshot.request.scope;
                other.request.question = "Another review-link request".into();
                let other_decision = other.request.id;
                view.state.rows = vec![snapshot, other];
                view.state.authorized_projects = vec![project];
                view.state.status = crate::decisions::InboxStatus::Ready;
                view.state.inbox_count = crate::decisions::InboxCountState::Ready(2);
                assert!(view.state.select(Some(decision)));
                view.detail_open = true;
                view.detail_visible = true;
                view.review_link_activation_request_id = 1;
                view.review_link_activation_pending = Some(decision);
                assert!(view.review_link_activation_is_current(1, decision));
                (decision, other_decision, 1)
            })
        });

        window.update(|window, cx| {
            view.update(cx, |view, cx| view.select(other_decision, window, cx));
        });
        let navigation_request_id = window.update(|_, cx| {
            let view = view.read(cx);
            assert_eq!(view.state.selected, Some(other_decision));
            assert!(view.detail_open);
            assert_eq!(view.review_link_activation_pending, None);
            assert!(!view.review_link_activation_is_current(request_id, decision));
            view.review_link_activation_request_id
        });

        window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.review_link_activation_pending = Some(other_decision);
                assert!(
                    view.review_link_activation_is_current(navigation_request_id, other_decision)
                );
            });
        });
        window.update(|_, cx| view.update(cx, |view, _| view.close_detail()));

        window.update(|_, cx| {
            let view = view.read(cx);
            assert!(!view.detail_open);
            assert_eq!(view.review_link_activation_pending, None);
            assert!(!view.review_link_activation_is_current(navigation_request_id, other_decision));
        });
    }

    #[gpui::test]
    #[allow(clippy::too_many_lines)] // Keep the mounted wide-to-narrow activation race in one end-to-end proof.
    fn wide_auto_selected_detail_opens_url_but_late_result_after_resize_does_not(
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

        let (decision, opened_url, stale_url) = window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.load_task = None;
                let (mut snapshot, _) = crate::decisions::tests::fixture();
                snapshot.request.scope = Scope::new(project, None, None).expect("project scope");
                snapshot.request.review_links = vec![ReviewLink::Url {
                    label: "Review issue".into(),
                    target: "https://example.test/issues/42".into(),
                }];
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
                    "https://example.test/issues/42",
                    "https://example.test/issues/43",
                )
            })
        });

        window.update(|window, cx| window.draw(cx).clear(cx));
        let first_request_id = window.update(|_, cx| {
            view.update(cx, |view, _| {
                assert!(!view.detail_open);
                assert!(view.detail_visible);
                view.review_link_activation_request_id = 1;
                view.review_link_activation_pending = Some(decision);
                1
            })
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
                view.complete_review_link_activation(
                    first_request_id,
                    decision,
                    url_result(opened_url),
                    cx,
                );
            });
        });
        assert_eq!(window.opened_url().as_deref(), Some(opened_url));

        let stale_request_id = window.update(|_, cx| {
            view.update(cx, |view, _| {
                view.review_link_activation_request_id = 2;
                view.review_link_activation_pending = Some(decision);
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
                    url_result(stale_url),
                    cx,
                );
            });
        });
        assert_eq!(window.opened_url().as_deref(), Some(opened_url));
        assert_eq!(
            window.update(|_, cx| view.read(cx).review_link_activation_pending),
            None
        );
    }

    #[test]
    fn review_link_display_keeps_typed_targets_and_removes_display_controls() {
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
        assert_eq!(
            DecisionsView::review_link_display(&url),
            ("URL", "https://example.test/releases".into())
        );
        assert_eq!(
            DecisionsView::review_link_display(&file),
            ("Project file", "plans/next.md".into())
        );
        let (kind, target) = DecisionsView::review_link_display(&artifact);
        assert_eq!(kind, "Artifact");
        assert!(target.starts_with("artifacts/build.zip · "));
        assert!(target.ends_with(&ContentHash::sha256(b"build").to_string()));
    }

    #[test]
    fn text_preview_keeps_lines_and_shows_directional_controls_as_escapes() {
        let preview = DecisionsView::review_link_preview_from_payload(
            "Plan",
            "plan.txt",
            Some("text/plain"),
            "first line\n\u{202e}second\tline".as_bytes().to_vec(),
        );

        assert_eq!(
            preview,
            ReviewLinkPreview::Text {
                label: "Plan".into(),
                file_name: "plan.txt".into(),
                media_type: Some("text/plain".into()),
                content: "first line\n\\u{202E}second\tline".into(),
            }
        );
    }

    #[test]
    fn invalid_utf8_preview_stays_uninterpreted_as_binary() {
        let preview = DecisionsView::review_link_preview_from_payload(
            "Archive",
            "archive.bin",
            Some("application/octet-stream"),
            vec![0xff, 0x00, 0x80],
        );

        assert_eq!(
            preview,
            ReviewLinkPreview::Binary {
                label: "Archive".into(),
                file_name: "archive.bin".into(),
                media_type: Some("application/octet-stream".into()),
            }
        );
    }

    #[test]
    fn valid_utf8_binary_control_bytes_stay_uninterpreted() {
        let preview = DecisionsView::review_link_preview_from_payload(
            "Binary",
            "payload.dat",
            Some("text/plain"),
            vec![0x00, 0x01, 0x02],
        );

        assert_eq!(
            preview,
            ReviewLinkPreview::Binary {
                label: "Binary".into(),
                file_name: "payload.dat".into(),
                media_type: Some("text/plain".into()),
            }
        );
    }

    #[test]
    fn declared_binary_media_type_stays_uninterpreted_when_utf8() {
        let preview = DecisionsView::review_link_preview_from_payload(
            "Document",
            "document.pdf",
            Some("application/pdf"),
            b"%PDF-1.7".to_vec(),
        );

        assert_eq!(
            preview,
            ReviewLinkPreview::Binary {
                label: "Document".into(),
                file_name: "document.pdf".into(),
                media_type: Some("application/pdf".into()),
            }
        );
    }
}
