use super::*;
use crate::components::back_button;
use crate::components::{page_title, segmented_control};
use crate::theme::ActiveHullTheme as _;

const INBOX_COUNT_SIZE: f32 = 20.0;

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
    pub(crate) fn render_header(cx: &gpui::App) -> gpui::Div {
        // The list is a full-height pane, so its title starts at the top.
        div()
            .w_full()
            .px(px(spacing::MD))
            .pt(px(crate::shell::title_strip_top(cx) + spacing::MD))
            .pb(px(spacing::XS))
            .child(page_title("Inbox"))
    }

    fn select_filter(&mut self, filter: InboxTab, window: &mut Window, cx: &mut Context<Self>) {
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
        self.reload(false, cx);
    }

    fn render_tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let count = self.inbox_count(cx);
        let row = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(spacing::XS))
                .child(label)
        };
        let waiting = row("Needs you").when_some(
            match count {
                crate::decisions::InboxCountState::Ready(count) if count > 0 => Some(count),
                _ => None,
            },
            |row, count| {
                row.child(
                    div()
                        .min_w(px(INBOX_COUNT_SIZE))
                        .h(px(INBOX_COUNT_SIZE))
                        .px(px(spacing::XXS))
                        .rounded_full()
                        .bg(theme.selected)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(crate::theme::LABEL_SIZE))
                        .text_color(theme.text_muted)
                        .child(count.to_string()),
                )
            },
        );
        let segments = segmented_control(
            "inbox-tab",
            [
                (waiting_tab_label(count).into(), waiting.into_any_element()),
                (
                    INBOX_FILTER_ORDER[1].into(),
                    row("Answered").into_any_element(),
                ),
            ],
            usize::from(self.state.filter == InboxTab::Answered),
            self.state.answer_in_flight,
            |this: &mut Self, index, window, cx| {
                let filter = [InboxTab::NeedsYou, InboxTab::Answered][index];
                this.select_filter(filter, window, cx);
            },
            window,
            cx,
        );
        inbox_tab_row(cx).child(segments.track_focus(&self.segment_group_focus))
    }
}

fn inbox_tab_row(cx: &gpui::App) -> gpui::Div {
    div()
        .h(px(LIST_ROW_HEIGHT + spacing::MD + spacing::XXXS))
        .px(px(spacing::MD))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(cx.hull_theme().border)
}

pub(crate) fn unavailable_inbox_header<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let segments = segmented_control(
        "inbox-tab",
        ["Needs you", "Answered"].map(|label| (label.into(), label.into_any_element())),
        0,
        true,
        |_: &mut V, _, _, _| {},
        window,
        cx,
    );
    div()
        .child(DecisionsView::render_header(cx))
        .child(inbox_tab_row(cx).child(segments))
}

fn waiting_tab_label(count: crate::decisions::InboxCountState) -> String {
    match count {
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
        let list = div()
            .w(px(INBOX_LIST_WIDTH))
            .min_w(px(INBOX_LIST_MIN_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border)
            .relative()
            .child(Self::render_header(cx))
            .child(self.render_tabs(window, cx))
            .child(self.render_list(window, cx).w_full().flex_1().min_h_0());
        let narrow = window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT);
        let detail = self.render_detail(window, cx);
        // A question's project file opens beside it, or in its place when there is no room.
        let detail = self
            .file_preview
            .update(cx, |preview, cx| {
                // The back row spans both panes, so the split starts below it.
                let reaches_top = !(narrow && self.detail_open);
                preview.render_split(detail.into_any_element(), reaches_top, window, cx)
            })
            // Beside the list, the pair shares what the list leaves.
            .min_w_0();
        let content = if narrow && self.detail_open {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_start()
                        .px_6()
                        .pt(px(crate::shell::title_strip_top(cx) + spacing::XS))
                        .child(back_button("inbox-back", "questions").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.close_detail(window, cx);
                                this.focus_visible_row(window, cx);
                                cx.notify();
                            },
                        ))),
                )
                .child(detail.w_full())
        } else if narrow {
            div().flex_1().min_h_0().flex().child(list.w_full())
        } else {
            div().flex_1().min_h_0().flex().child(list).child(detail)
        };
        let root = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(BODY_SIZE))
            .when(self.submitted_decisions.keys().any(|decision| self.source_interrupted(*decision)) && self.state.selected.is_none_or(|selected| !self.source_interrupted(selected)), |root| {
                root.child(div().id("inbox-source-interrupted").debug_selector(|| "inbox-source-interrupted".to_owned()).w_full().px_4().text_color(theme.text_muted).child("An earlier question could not resume. See Answered, then send a message to continue."))
            })
            .child(content);
        root.key_context(if self.detail_open {
            if self.dictation.read(cx).is_active(cx) {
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
            // Escape closes an open file first and keeps the question.
            if this.file_preview.read(cx).is_open() {
                this.close_file_preview(window, cx);
                window.prevent_default();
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
        .on_action(|_: &FocusNextInboxControl, window, cx| {
            window.focus_next(cx);
            window.prevent_default();
        })
        .on_action(|_: &FocusPreviousInboxControl, window, cx| {
            window.focus_prev(cx);
            window.prevent_default();
        })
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
