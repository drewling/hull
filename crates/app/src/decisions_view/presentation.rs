use super::*;
use crate::components::page_title;
use crate::theme::ActiveHullTheme as _;

pub(crate) fn option_button_label(option_label: &str, payload: &DecisionResponsePayload) -> String {
    match payload {
        DecisionResponsePayload::Choose { value } => {
            let DecisionValue::Text(value) = value;
            if value.is_empty() || value == option_label {
                option_label.to_owned()
            } else {
                format!("{option_label} {value}")
            }
        }
        _ => option_label.to_owned(),
    }
}

impl DecisionsView {
    fn render_toast(&mut self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let theme = cx.hull_theme();
        let toast_text = self.notices.toast.as_ref()?.text.clone();
        let toast_view = div()
            .id("inbox-toast")
            .absolute()
            .bottom(px(spacing::XL + spacing::LG))
            .right_4()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_3()
            .bg(theme.raised)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_size(px(META_SIZE))
            .child(toast_text)
            .on_hover(cx.listener(|this, hovered, _, _cx| {
                if let Some(toast) = &mut this.notices.toast {
                    toast.set_hovered(*hovered, Instant::now());
                }
            }));
        Some(toast_view)
    }

    fn render_header() -> gpui::Div {
        div()
            .w_full()
            .h(px(PAGE_TITLE_LINE + spacing::SM * 2.))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .flex()
            .items_center()
            .justify_between()
            .child(page_title("Inbox"))
    }

    fn select_filter(
        &mut self,
        filter: DecisionInboxFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.filter == filter || self.state.answer_in_flight {
            return;
        }
        let selected = self.state.selected;
        self.state.change_filter(filter);
        if self.state.selected != selected {
            self.cancel_answer_recording(cx);
            self.editor_decision = None;
            self.editor.update(cx, |editor, cx| {
                editor.set_value(String::new(), window, cx);
            });
        }
        self.close_detail(window, cx);
        self.confirmation = None;
        self.reload(false, cx);
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let tabs = div()
            .h(px(LIST_ROW_HEIGHT + spacing::XS))
            .px_3()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme.border);
        let mut segments = div()
            .h(px(CONTROL_HEIGHT_SM + spacing::XXS * 2.))
            .p(px(spacing::XXS))
            .flex()
            .items_center()
            .gap(px(spacing::XXS))
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface);
        let waiting_label = waiting_tab_label(&self.state);
        for (index, label, filter) in [
            (
                0usize,
                waiting_label.as_str(),
                DecisionInboxFilter::WaitingOnYou,
            ),
            (1, INBOX_FILTER_ORDER[1], DecisionInboxFilter::Answered),
        ] {
            let selected = self.state.filter == filter;
            let mut button = Button::new(("inbox-tab", index))
                .label(label)
                .small()
                .ghost()
                .rounded(px(CONTROL_RADIUS))
                .text_color(if selected {
                    theme.text
                } else {
                    theme.text_muted
                })
                .disabled(self.state.answer_in_flight)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_filter(filter, window, cx);
                }));
            if selected {
                button = button.bg(theme.raised);
            }
            segments = segments.child(inbox_button_tooltip(button, "Switch tabs · ←/→".to_owned()));
        }
        tabs.child(segments)
    }

    pub(super) fn grouped_visible_ids(&self) -> Vec<(String, Vec<DecisionId>)> {
        let mut groups: Vec<(Option<ProjectId>, String, Vec<DecisionId>)> = Vec::new();
        for row in &self.state.rows {
            let project = row.request.scope.project();
            let name = project.map_or_else(
                || "Hull".to_owned(),
                |project| {
                    self.state
                        .project_names
                        .get(&project)
                        .cloned()
                        .unwrap_or_else(|| project.to_string())
                },
            );
            if let Some((_, _, ids)) = groups.iter_mut().find(|(id, _, _)| *id == project) {
                ids.push(row.request.id);
            } else {
                groups.push((project, name, vec![row.request.id]));
            }
        }
        groups.sort_by(|(left_id, left, _), (right_id, right, _)| {
            left.to_lowercase()
                .cmp(&right.to_lowercase())
                .then_with(|| left_id.cmp(right_id))
        });
        groups
            .into_iter()
            .map(|(_, name, ids)| (name, ids))
            .collect()
    }
}

fn waiting_tab_label(state: &InboxState) -> String {
    match state.inbox_count {
        crate::decisions::InboxCountState::Ready(count) => {
            if count == 0 {
                "Needs you".to_owned()
            } else {
                format!("Needs you  {count}")
            }
        }
        crate::decisions::InboxCountState::Loading | crate::decisions::InboxCountState::Failed => {
            "Needs you".to_owned()
        }
    }
}

impl Render for DecisionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.inline {
            return self.render_inline_answer(window, cx).into_any_element();
        }
        let theme = cx.hull_theme();
        let tabs = self.render_tabs(cx);
        let list = self.render_list(cx);
        let detail = self.render_detail(window, cx);
        let narrow = window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT);
        let content = if narrow && self.detail_open {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div().w_full().flex().justify_start().px_6().child(
                        Button::new("inbox-back")
                            .label("‹ Questions")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_detail(window, cx);
                                this.focus_visible_row(window, cx);
                                cx.notify();
                            })),
                    ),
                )
                .child(detail.w_full())
        } else if narrow {
            div().flex_1().min_h_0().flex().child(list.w_full())
        } else {
            div().flex_1().min_h_0().flex().child(list).child(detail)
        };
        let mut root = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .child(Self::render_header())
            .when(self.submitted_decisions.keys().any(|decision| self.interrupted_decisions.contains(decision)) && self.state.selected.is_none_or(|selected| !self.interrupted_decisions.contains(&selected)), |root| {
                root.child(div().id("inbox-source-interrupted").debug_selector(|| "inbox-source-interrupted".to_owned()).w_full().px_4().text_color(theme.text_muted).child("An earlier question could not resume. See Answered, then send a message to continue."))
            })
            .child(tabs)
            .when_some(self.state.answer_confirmation.as_ref(), |root, message| {
                root.child(render_answer_confirmation(message, cx))
            })
            .child(content);
        if let Some(toast_view) = self.render_toast(cx) {
            root = root.child(toast_view);
        }
        root.key_context(if self.detail_open {
            if self.confirmation.is_some() || self.dictation.read(cx).is_active(cx) {
                "Inbox detail_open = true Input"
            } else {
                "Inbox detail_open = true"
            }
        } else {
            "Inbox"
        })
        .track_focus(&self.focus_handle)
        .on_action(cx.listener(|this, _: &CloseInboxDetail, window, cx| {
            // GPUI dispatches this action before raw handlers can change context during a held Escape.
            if this.escape_key_down || !this.detail_open || this.inline {
                return;
            }
            this.close_detail(window, cx);
            if window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT) {
                this.focus_visible_row(window, cx);
            }
            window.prevent_default();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &MoveNextInboxItem, window, cx| {
            this.handle_inbox_selection_move(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &MovePreviousInboxItem, window, cx| {
            this.handle_inbox_selection_move(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ActivateInboxItem, window, cx| {
            this.activate_inbox_item(window, cx);
        }))
        .on_action(cx.listener(|this, _: &FocusInboxChoices, window, cx| {
            this.focus_inbox_choices(window, cx);
        }))
        .capture_key_down(cx.listener(|this, event, window, cx| {
            if this.handle_inbox_key(event, window, cx) {
                cx.stop_propagation();
            }
        }))
        .on_modifiers_changed(
            cx.listener(|this, event: &gpui::ModifiersChangedEvent, _, cx| {
                this.dictation.update(cx, |dictation, cx| {
                    dictation.modifiers_changed(event.modifiers, cx)
                });
            }),
        )
        .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, cx| {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                this.escape_key_down = false;
            }
            if this
                .dictation
                .update(cx, |dictation, cx| dictation.key_up(event, cx))
            {
                cx.stop_propagation();
            }
        }))
        .into_any_element()
    }
}

pub(super) fn render_answer_confirmation(
    message: &str,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .id("inbox-accepted-confirmation")
        .role(gpui::Role::Status)
        .w_full()
        .px_4()
        .py_2()
        .bg(theme.raised)
        .text_color(theme.text)
        .child(message.to_owned())
}
