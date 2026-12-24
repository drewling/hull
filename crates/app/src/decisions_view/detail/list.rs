use super::*;

const INBOX_ROW_MIN_HEIGHT: f32 = 64.0;
const INBOX_ROW_QUESTION_LINE_HEIGHT: f32 = 15.0;
const INBOX_SELECTED_BORDER_OPACITY: f32 = 0.4;

impl DecisionsView {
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
        let project = request.scope.project().map_or("Hull", |project| {
            self.state
                .project_names
                .get(&project)
                .map_or("Unknown project", String::as_str)
        });
        let question = join_question_punctuation(
            crate::components::plain_text(&request.question)
                .replace("\r\n", " ")
                .replace(['\r', '\n'], " "),
        );
        let answered = self.state.filter == InboxTab::Answered;
        let age = crate::format::relative_age_since(request.created_at);
        let selected = self.state.selected == Some(id);
        let row = crate::components::outlined_surface(
            HullRow::new(("decision", index)).selected(selected),
            theme,
        );
        let mut row = row
            .border_color(if selected {
                theme.focus.opacity(INBOX_SELECTED_BORDER_OPACITY)
            } else {
                theme.border
            })
            .bg(theme.bg)
            .when(selected, |row| row.hover_background(theme.bg))
            .accessibility_label(request.question.clone())
            .tooltip(format!(
                "{}\n{}",
                request.question,
                inbox_keyboard_hint_for(cx.try_global::<crate::keymap::KeymapState>()),
            ))
            .w_full()
            .min_h(px(INBOX_ROW_MIN_HEIGHT))
            .px(px(spacing::SM + spacing::XXXS))
            .py(px(spacing::XS + spacing::XXXS))
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(requester_icon(
                        request.scope.project(),
                        request.origin.requester,
                        &self.state.seat_names,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(LABEL_SIZE))
                            .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(format!("{requester} · {project}")),
                    )
                    .child(
                        div()
                            .text_size(px(LABEL_SIZE))
                            .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
                            .text_color(theme.text_faint)
                            .child(age),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .mt(px(spacing::XXS))
                    .pl(px(ICON_SIZE + spacing::XS))
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(px(BODY_SIZE))
                    .line_height(px(INBOX_ROW_QUESTION_LINE_HEIGHT))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if answered {
                        theme.text_muted
                    } else {
                        theme.text
                    })
                    .child(question),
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
                .px(px(spacing::MD))
                .py(px(spacing::XXS))
                .debug_selector(|| "inbox-waiting-row".to_owned())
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

    pub(in crate::decisions_view) fn render_list(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let scroll = self.list_scroll.clone();
        let next = self
            .state
            .next
            .filter(|_| self.failed_load.is_none() && self.state.status == InboxStatus::Ready);
        let scope = self.project_scope;
        let filter = self.state.filter;
        let view = cx.weak_entity();
        let mut list = div()
            .on_children_prepainted(move |_, window, _| {
                if next.is_some() && scroll.max_offset().y + scroll.offset().y <= px(64.) {
                    let view = view.clone();
                    let scroll = scroll.clone();
                    window.on_next_frame(move |_, cx| {
                        view.update(cx, |view, cx| {
                            if view.project_scope != scope
                                || view.state.filter != filter
                                || scroll.max_offset().y + scroll.offset().y > px(64.)
                            {
                                return;
                            }
                            if let Some(cursor) = next
                                && view.state.next == Some(cursor)
                                && view.state.status == InboxStatus::Ready
                                && view.failed_load.is_none()
                            {
                                view.reload(true, cx);
                            }
                        })
                        .ok();
                    });
                }
            })
            .w(px(INBOX_LIST_WIDTH))
            .min_w(px(INBOX_LIST_MIN_WIDTH))
            .h_full()
            .flex()
            .flex_col();
        let has_loaded_items = !self.state.rows.is_empty();
        let retained_failure = self.retained_load_failure();
        if self.state.status == InboxStatus::Loading && !has_loaded_items {
            let status = div()
                .id("inbox-loading")
                .role(gpui::Role::Status)
                .aria_label("Loading questions");
            let status = if self.state.skeleton_visible(Instant::now()) {
                status.children((0..3).map(|_| {
                    div().h(px(INBOX_SKELETON_ROW_HEIGHT)).p_3().child(
                        div()
                            .h(px(INBOX_SKELETON_LINE_HEIGHT))
                            .w_full()
                            .bg(theme.hover),
                    )
                }))
            } else {
                status.child(loading_state("Loading questions…", cx))
            };
            list = list.child(status.test_support());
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
                )));
            list = list.child(scroll_list);
        } else {
            if self.state.rows.iter().any(|r| self.state.is_aside(r)) {
                list = list.child(
                    action_button("show-set-aside", ActionVariant::Default, ActionSize::Small)
                        .label(if self.state.show_aside {
                            "Hide set aside"
                        } else {
                            "Show set aside"
                        })
                        .disabled(self.state.answer_in_flight)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.state.show_aside = !view.state.show_aside;
                            view.sync_aside_selection(window, cx);
                        })),
                );
            }
            let rows = self
                .state
                .grouped_visible_ids()
                .into_iter()
                .flat_map(|(_, ids)| ids)
                .enumerate()
                .filter_map(|(index, id)| self.render_decision_row(id, index, cx))
                .collect::<Vec<_>>();
            let scroll_list = div()
                .id("inbox-list")
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.list_scroll)
                .pt(px(spacing::SM))
                .children(rows);
            list = list.child(scroll_list);
        }
        use crate::toast_stack::ToastWindowExt as _;
        let page_error = self.failed_load.is_some_and(|(_, append)| append)
            && self.state.status == InboxStatus::Ready;
        let error_message = if retained_failure.is_some() {
            "Couldn’t refresh the Inbox."
        } else if page_error {
            "Couldn’t load more questions."
        } else {
            "Couldn’t load the Inbox."
        };
        if let Some((request, _)) = self.failed_load
            && !window.has_toast1::<DecisionsView>(error_message, cx)
        {
            list = list.child(crate::components::error_state(
                "retry-inbox-load",
                error_message,
                self.state.status == InboxStatus::Loading,
                cx.listener(move |this, _, _, cx| this.retry_list_load(request, cx)),
                cx,
            ));
        }
        list
    }
}
