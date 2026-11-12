use super::*;

impl DecisionsView {
    pub(in crate::decisions_view) fn list_load_message(&self) -> Option<&'static str> {
        match self.state.status {
            InboxStatus::Failed if !self.state.rows.is_empty() => {
                Some("Could not refresh Inbox. Showing your last loaded items.")
            }
            InboxStatus::Failed => Some("Could not load Inbox"),
            InboxStatus::Disconnected => Some("Inbox connection stopped"),
            InboxStatus::Loading | InboxStatus::Ready => None,
        }
    }

    pub(in crate::decisions_view) fn render_decision_row(
        &self,
        id: DecisionId,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = cx.hull_theme();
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
        let mut row = HullRow::new(("decision", index))
            .selected(selected)
            .accessibility_label(request.question.clone())
            .tooltip(format!(
                "{}\n{}",
                request.question,
                inbox_keyboard_hint_for(cx.try_global::<crate::keymap::KeymapState>()),
            ))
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

    pub(in crate::decisions_view) fn render_list(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let mut list = div()
            .w(px(INBOX_LIST_WIDTH))
            .min_w(px(INBOX_LIST_MIN_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border);
        list = self.render_list_status(list, cx);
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
            list = list.child(loading_state("Loading questions…", cx));
        } else if self.state.visible_rows().next().is_none()
            && self.state.status == InboxStatus::Ready
        {
            let guidance = match self.state.filter {
                DecisionInboxFilter::WaitingOnYou => "Questions for you will appear here.",
                DecisionInboxFilter::InProgressElsewhere => {
                    "Questions your teammates are handling will appear here."
                }
                DecisionInboxFilter::Answered => "Completed decisions will appear here.",
            };
            list = list.child(div().p_6().child(empty_state(
                IconName::Inbox,
                self.state.empty_message(),
                guidance,
                cx,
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
                if let Some(row) = self.render_decision_row(id, index, cx) {
                    rows.push(row);
                }
            }
            let scroll_list = div()
                .id("inbox-list")
                .flex_1()
                .overflow_y_scroll()
                .children(rows);
            list = list.child(scroll_list);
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

    fn render_list_status(&self, mut list: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        #[cfg(feature = "offscreen-capture")]
        let forced_stale = std::env::var_os("HULL_INBOX_CAPTURE_STALE").is_some();
        #[cfg(not(feature = "offscreen-capture"))]
        let forced_stale = false;
        let stale = !self.state.rows.is_empty()
            && (self.state.status == InboxStatus::Failed || forced_stale);
        let message = if forced_stale && stale {
            Some("Could not refresh Inbox. Showing your last loaded items.")
        } else {
            self.list_load_message()
        };
        if let Some(message) = message {
            if stale {
                let tooltip = inbox_shortcut_label(
                    cx.try_global::<crate::keymap::KeymapState>(),
                    crate::keymap::ActionId::RetryInbox,
                    "R",
                    "Retry",
                );
                return list.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px_3()
                        .py_2()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(spacing::SM))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(div().w_full().min_w_0().child(message))
                        .child(inbox_button_tooltip(
                            Button::new("retry-inbox-refresh")
                                .label("Retry")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
                            tooltip,
                        )),
                );
            }
            list = list.child(error_state(
                "retry-inbox-load",
                message,
                false,
                cx.listener(|this, _, _, cx| this.reload(false, cx)),
                cx,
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
}
