use super::*;
use gpui_component::ElementExt as _;

impl DecisionsView {
    pub(in crate::decisions_view) fn list_load_message(&self) -> Option<&'static str> {
        match self.state.status {
            InboxStatus::Failed | InboxStatus::Disconnected if !self.state.rows.is_empty() => {
                Some("Couldn’t refresh the Inbox. Showing your last loaded items.")
            }
            InboxStatus::Failed | InboxStatus::Disconnected => Some("Couldn’t load the Inbox."),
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
        let snapshot = self
            .state
            .rows
            .iter()
            .chain(&self.state.handling_rows)
            .find(|row| row.request.id == id)?;
        let request = &snapshot.request;
        let requester = seat_name(
            request.scope.project(),
            request.origin.requester,
            &self.state.seat_names,
        );
        let summary = request.blocked.summary.trim();
        let handling = self
            .state
            .handling_rows
            .iter()
            .any(|row| row.request.id == id);
        let subtitle = if handling {
            "Hull is handling this".to_owned()
        } else if summary.is_empty() {
            requester.to_owned()
        } else {
            format!("{requester} · {summary}")
        };
        let answered = self.state.filter == InboxTab::Answered;
        let age = crate::format::relative_age_since(request.created_at);
        let selected = self.state.selected == Some(id);
        let row_kind = if handling {
            "handling-decision"
        } else {
            "decision"
        };
        let mut row = HullRow::new((row_kind, index))
            .selected(selected)
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(if selected {
                theme.selected
            } else {
                theme.raised
            })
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
            this.select(id, true, window, cx);
        }));
        let reveal = self.reveal_selected_row.clone();
        let scroll = self.list_scroll.clone();
        Some(
            div()
                .id(format!("inbox-row-reveal-{id}"))
                .w_full()
                .px(px(spacing::XS))
                .py(px(spacing::XXS))
                .debug_selector(move || {
                    if handling {
                        "inbox-handling-row"
                    } else {
                        "inbox-waiting-row"
                    }
                    .to_owned()
                })
                .on_prepaint(move |bounds, window, _| {
                    if !selected || !reveal.replace(false) {
                        return;
                    }
                    let viewport = scroll.bounds();
                    let offset = scroll.offset();
                    let target = if bounds.top() < viewport.top() {
                        offset.y + viewport.top() - bounds.top()
                    } else if bounds.bottom() > viewport.bottom() {
                        offset.y + viewport.bottom() - bounds.bottom()
                    } else {
                        return;
                    };
                    scroll.set_offset(gpui::point(
                        offset.x,
                        target.clamp(-scroll.max_offset().y, px(0.)),
                    ));
                    window.request_animation_frame();
                })
                .child(row)
                .into_any_element(),
        )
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
        } else if self.state.rows.is_empty() && self.state.status == InboxStatus::Ready {
            let guidance = match self.state.filter {
                InboxTab::NeedsYou => "Questions for you will appear here.",
                InboxTab::Answered => "Completed decisions will appear here.",
            };
            let scroll_list = div()
                .id("inbox-list")
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.list_scroll)
                .child(div().p_4().child(empty_state(
                    IconName::Inbox,
                    self.state.empty_message(),
                    guidance,
                    cx,
                )))
                .when_some(self.render_handling_group(cx), |list, group| {
                    list.child(group)
                });
            list = list.child(scroll_list);
        } else {
            let mut entries = Vec::new();
            for (name, ids) in self.state.grouped_visible_ids() {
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
                .track_scroll(&self.list_scroll)
                .children(rows)
                .when_some(self.render_handling_group(cx), |list, group| {
                    list.child(group)
                });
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

    fn render_handling_group(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.state.filter != InboxTab::NeedsYou {
            return None;
        }
        if self.state.handling_load.error
            && self.state.handling_count.is_none_or(|count| count == 0)
        {
            return Some(
                error_state(
                    "retry-handling-inbox",
                    "Could not load team questions.",
                    false,
                    cx.listener(|this, _, _, cx| this.reload(false, cx)),
                    cx,
                )
                .into_any_element(),
            );
        }
        let count = self.state.handling_count?;
        if count == 0 {
            return None;
        }
        let expanded = self.state.handling_expanded;
        let mut group = div().w_full().flex().flex_col().pt_2().child(
            div().w_full().flex().justify_start().child(
                Button::new("handling-inbox-toggle")
                    .label(format!("Hull is handling {count}"))
                    .icon(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .accessibility_label(format!(
                        "Hull is handling {count}, {}",
                        if expanded { "expanded" } else { "collapsed" }
                    ))
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_handling(window, cx))),
            ),
        );
        if self.state.handling_load.error {
            group = group.child(error_state(
                "retry-handling-refresh",
                "Could not refresh team questions.",
                false,
                cx.listener(|this, _, _, cx| this.reload(false, cx)),
                cx,
            ));
        }
        if expanded {
            group = group.children(self.render_handling_rows(cx));
        }
        Some(group.into_any_element())
    }

    fn toggle_handling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.handling_expanded = !self.state.handling_expanded;
        if !self.state.handling_expanded
            && self
                .state
                .handling_rows
                .iter()
                .any(|row| Some(row.request.id) == self.state.selected)
        {
            self.state.select(None);
            self.close_detail(window, cx);
        }
        cx.notify();
    }

    fn render_handling_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut rows: Vec<_> = self
            .state
            .handling_rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                self.render_decision_row(row.request.id, self.state.rows.len() + index, cx)
            })
            .collect();
        if self.state.handling_next.is_some() && !self.state.handling_load.error {
            rows.push(
                Button::new("more-handling-inbox")
                    .label("Load more")
                    .small()
                    .ghost()
                    .disabled(self.state.handling_load.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_more_handling(cx)))
                    .into_any_element(),
            );
        }
        rows
    }

    fn render_list_status(&self, mut list: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        #[cfg(feature = "offscreen-capture")]
        let forced_stale = cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some_and(|scenario| scenario.inbox_stale);
        #[cfg(not(feature = "offscreen-capture"))]
        let forced_stale = false;
        let stale = !self.state.rows.is_empty()
            && (matches!(
                self.state.status,
                InboxStatus::Failed | InboxStatus::Disconnected
            ) || forced_stale);
        let message = if forced_stale && stale {
            Some("Couldn’t refresh the Inbox. Showing your last loaded items.")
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
                                .w(px(INBOX_REFRESH_RETRY_BUTTON_WIDTH))
                                .h(px(CONTROL_HEIGHT))
                                .rounded(px(CONTROL_RADIUS))
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
                            tooltip,
                        )),
                );
            }
            let tooltip = inbox_shortcut_label(
                cx.try_global::<crate::keymap::KeymapState>(),
                crate::keymap::ActionId::RetryInbox,
                "R",
                "Retry",
            );
            list = list.child(
                div()
                    .w_full()
                    .mt(px(spacing::SM))
                    .pt(px(spacing::XL))
                    .px(px(spacing::XL))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(LABEL_SIZE))
                            .text_color(theme.status_error)
                            .child(message),
                    )
                    .child(inbox_button_tooltip(
                        Button::new("retry-inbox-load")
                            .label("Retry")
                            .w(px(INBOX_LOAD_RETRY_BUTTON_WIDTH))
                            .h(px(CONTROL_HEIGHT))
                            .rounded(px(CONTROL_RADIUS))
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
                        tooltip,
                    )),
            );
        }
        list
    }
}
