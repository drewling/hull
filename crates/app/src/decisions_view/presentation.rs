use super::*;
use gpui_component::IconName;

pub(crate) fn option_button_label(option_label: &str, payload: &DecisionResponsePayload) -> String {
    match payload {
        DecisionResponsePayload::Choose { value } => {
            let value = detail::value_label(value);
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
    fn render_snooze_toast(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let toast_text = self.notices.toast.as_ref()?.text.clone();
        let mut toast_view = div()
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
        if let Some(id) = self.snoozed_toast {
            toast_view = toast_view.child(
                Button::new("undo-snooze")
                    .track_focus(&self.snooze_undo_focus_handle)
                    .tab_stop(true)
                    .accessibility_label("Undo snooze")
                    .label("Undo")
                    .small()
                    .ghost()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.undo_snooze(id, window, cx);
                    })),
            );
        }
        Some(toast_view)
    }

    fn render_header(cx: &mut Context<Self>) -> gpui::Div {
        div()
            .w_full()
            .h(px(PAGE_TITLE_LINE + spacing::SM * 2.))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_size(px(PAGE_TITLE_SIZE)).child("Inbox"))
            .child(
                Button::new("refresh-inbox")
                    .icon(IconName::RefreshCw)
                    .small()
                    .ghost()
                    .accessibility_label("Refresh inbox")
                    .tooltip("Refresh inbox")
                    .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
            )
    }

    fn render_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut tabs = div()
            .h(px(LIST_ROW_HEIGHT))
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .border_b_1()
            .border_color(theme.border);
        let waiting_label = match self.state.inbox_count {
            crate::decisions::InboxCountState::Ready(count) => format!(
                "Waiting on you  {}",
                self.state.displayed_waiting_count(count)
            ),
            crate::decisions::InboxCountState::Loading
            | crate::decisions::InboxCountState::Failed => "Waiting on you".to_owned(),
        };
        for (index, label, filter) in [
            (
                0usize,
                waiting_label.as_str(),
                DecisionInboxFilter::WaitingOnYou,
            ),
            (
                1,
                INBOX_FILTER_ORDER[1],
                DecisionInboxFilter::InProgressElsewhere,
            ),
            (2, INBOX_FILTER_ORDER[2], DecisionInboxFilter::Answered),
        ] {
            let selected = self.state.filter == filter;
            tabs = tabs.child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        Button::new(("inbox-tab", index))
                            .label(label)
                            .small()
                            .ghost()
                            .bg(if selected { theme.selected } else { theme.bg })
                            .text_color(if selected {
                                theme.accent
                            } else {
                                theme.text_muted
                            })
                            .disabled(self.state.answer_in_flight)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.change_filter(filter);
                                this.confirmation = None;
                                this.reload(false, cx);
                            })),
                    )
                    .child(div().h(px(spacing::XXXS)).w_full().bg(if selected {
                        theme.accent
                    } else {
                        theme.bg
                    })),
            );
        }
        let keymap = cx.try_global::<crate::keymap::KeymapState>();
        let shortcut =
            |action| keymap.and_then(|keymap| crate::keymap::display_state_chord(action, keymap));
        let mut hints = Vec::new();
        let movement = [
            shortcut(crate::keymap::ActionId::PreviousInbox).unwrap_or_else(|| "↑".to_owned()),
            shortcut(crate::keymap::ActionId::NextInbox).unwrap_or_else(|| "↓".to_owned()),
        ];
        hints.push(format!("{}/{} move", movement[0], movement[1]));
        if self.current_proposal_is_actionable() {
            if let Some(chord) = shortcut(crate::keymap::ActionId::AcceptInbox) {
                hints.push(format!("{chord} accept suggestion"));
            }
            if let Some(chord) = shortcut(crate::keymap::ActionId::RejectInbox) {
                hints.push(format!("{chord} reject"));
            }
        }
        if let Some(chord) = shortcut(crate::keymap::ActionId::SnoozeInbox) {
            hints.push(format!("{chord} snooze"));
        }
        if self.can_retry_selected()
            && let Some(chord) = shortcut(crate::keymap::ActionId::RetryInbox)
        {
            hints.push(format!("{chord} retry"));
        }
        tabs = tabs.child(
            div()
                .text_size(px(LABEL_SIZE))
                .text_color(theme.text_muted)
                .child(hints.join(" · ")),
        );
        tabs
    }

    pub(super) fn grouped_visible_ids(&self) -> Vec<(String, Vec<DecisionId>)> {
        let mut groups: Vec<(ProjectId, String, Vec<DecisionId>)> = Vec::new();
        for row in self.state.visible_rows() {
            let project = row.request.scope.project();
            let name = self
                .state
                .project_names
                .get(&project)
                .cloned()
                .unwrap_or_else(|| project.to_string());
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

impl Render for DecisionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_snooze_undo_focus_tracking(window, cx);
        if self.editor_decision != self.state.selected {
            self.invalidate_answer_voice(cx);
            self.inbox_voice.target_id = hull_core::VoiceTargetId::new();
            self.inbox_voice.revision = hull_core::DraftRevision::new(0);
            self.editor_decision = self.state.selected;
            let draft = self.state.draft.clone();
            self.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
        }
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        self.schedule_pending_row_focus(window, cx);
        self.focus_confirmation_if_pending(window, cx);
        let tabs = self.render_tabs(&theme, cx);
        let list = self.render_list(window, &theme, cx);
        let detail = self.render_detail(window, &theme, cx);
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.detail_open = false;
                                cx.notify();
                            })),
                    ),
                )
                .child(detail)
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
            .child(Self::render_header(cx))
            .child(tabs)
            .when_some(self.state.answer_confirmation.as_ref(), |root, message| {
                root.child(render_answer_confirmation(message, &theme))
            })
            .child(content);
        if let Some(toast_view) = self.render_snooze_toast(&theme, cx) {
            root = root.child(toast_view);
        }
        root.key_context("Inbox")
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(|this, event, window, cx| {
                if this.handle_inbox_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }
}

impl DecisionsView {
    fn ensure_snooze_undo_focus_tracking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Button owns its focus handle in keyed state beneath this toast ID.
        // Keep that keyed state alive even while no toast is shown, and use
        // that same handle for focus traversal and toast lifetime.
        let snooze_undo_focus_handle = window
            .with_id("inbox-toast", |window| {
                window.with_id(std::any::type_name::<Button>(), |window| {
                    window.use_keyed_state("undo-snooze", cx, |_, cx| cx.focus_handle())
                })
            })
            .read(cx)
            .clone();
        if self.snooze_undo_focus_subscription.is_none() {
            self.snooze_undo_focus_handle = snooze_undo_focus_handle;
            self.snooze_undo_focus_subscription =
                Some(
                    cx.on_focus(&self.snooze_undo_focus_handle, window, |this, _, cx| {
                        if let Some(toast) = &mut this.notices.toast {
                            toast.set_focused(true, Instant::now());
                            cx.notify();
                        }
                    }),
                );
            self.snooze_undo_blur_subscription =
                Some(
                    cx.on_blur(&self.snooze_undo_focus_handle, window, |this, _, cx| {
                        if let Some(toast) = &mut this.notices.toast {
                            toast.set_focused(false, Instant::now());
                            cx.notify();
                        }
                    }),
                );
        }
    }
}

fn render_answer_confirmation(message: &str, theme: &Theme) -> impl IntoElement {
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
