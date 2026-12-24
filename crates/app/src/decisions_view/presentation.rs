use super::*;
use crate::components::page_title;
use crate::components::{ActionSize, link_action, surface_action};
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT};
use gpui_component::{ActiveTheme as _, FocusableExt as _};
use gpui_kit::base::spring;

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
    pub(crate) fn render_header() -> gpui::Div {
        div()
            .w_full()
            .h(px(PAGE_TITLE_LINE + spacing::MD))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .flex()
            .items_center()
            .justify_between()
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
        let (tabs, track) = inbox_tab_shell(cx);
        // The selected segment's pill slides between the two equal halves of the track.
        let slide = spring(
            "inbox-tab-pill",
            if self.state.filter == InboxTab::Answered {
                1.0_f32
            } else {
                0.0
            },
            cx.theme().motion_tokens().spring_control,
            window,
            cx,
        );
        let pill = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(gpui::relative(slide * 0.5))
            .w(gpui::relative(0.5))
            .child(
                div()
                    .size_full()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .bg(if theme.dark {
                        theme.selected
                    } else {
                        theme.raised
                    }),
            );
        let mut segments = track
            .relative()
            .gap_0()
            .track_focus(&self.segment_group_focus)
            .child(pill);
        let count = self.inbox_count(cx);
        let waiting_label = waiting_tab_label(count);
        for (index, label, filter) in [
            (0usize, waiting_label.as_str(), InboxTab::NeedsYou),
            (1, INBOX_FILTER_ORDER[1], InboxTab::Answered),
        ] {
            let selected = self.state.filter == filter;
            let button = surface_action(("inbox-tab", index), ActionSize::Default)
                .accessibility_label(label.to_owned())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(spacing::XS))
                        .child(if filter == InboxTab::NeedsYou {
                            "Needs you"
                        } else {
                            "Answered"
                        })
                        .when_some(
                            (filter == InboxTab::NeedsYou)
                                .then_some(count)
                                .and_then(|count| match count {
                                    crate::decisions::InboxCountState::Ready(count)
                                        if count > 0 =>
                                    {
                                        Some(count)
                                    }
                                    _ => None,
                                }),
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
                        ),
                )
                .flex_1()
                .h(px(CONTROL_HEIGHT))
                .rounded(px(CONTROL_HEIGHT / 2.))
                .focus_ring(false)
                .focus_visible({
                    let ring = crate::theme::inset_focus_shadow(cx, px(spacing::XXXS));
                    move |style| style.shadow(vec![ring])
                })
                .text_color(if selected {
                    theme.text
                } else {
                    theme.text_muted
                })
                .disabled(self.state.answer_in_flight)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_filter(filter, window, cx);
                }))
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if this.state.answer_in_flight
                            || event.keystroke.modifiers != gpui::Modifiers::default()
                        {
                            return;
                        }
                        // The two segment buttons are adjacent tab stops.
                        match (filter, event.keystroke.key.as_str()) {
                            (InboxTab::NeedsYou, "right") => {
                                this.select_filter(InboxTab::Answered, window, cx);
                                window.focus_next(cx);
                            }
                            (InboxTab::Answered, "left") => {
                                this.select_filter(InboxTab::NeedsYou, window, cx);
                                window.focus_prev(cx);
                            }
                            _ => return,
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    }),
                );
            segments = segments.child(button.tooltip("Switch tabs · ←/→"));
        }
        tabs.child(segments)
    }
}

fn inbox_tab_shell(cx: &gpui::App) -> (gpui::Div, gpui::Div) {
    let theme = cx.hull_theme();
    let height = CONTROL_HEIGHT_SM + spacing::XXS * 2.;
    (
        div()
            .h(px(LIST_ROW_HEIGHT + spacing::MD + spacing::XXXS))
            .px(px(spacing::MD))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme.border),
        div()
            .w_full()
            .h(px(height))
            .flex()
            .items_center()
            .gap(px(spacing::XXS))
            .rounded(px(height / 2.))
            .border_2()
            .border_color(theme.border)
            .bg(theme.surface),
    )
}

pub(crate) fn unavailable_inbox_header(cx: &gpui::App) -> gpui::Div {
    let (tabs, track) = inbox_tab_shell(cx);
    div()
        .child(DecisionsView::render_header())
        .child(
            tabs.child(track.children(["Needs you", "Answered"].map(|label| {
                surface_action(label, ActionSize::Default)
                    .label(label)
                    .flex_1()
                    .disabled(true)
            }))),
        )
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
            .child(Self::render_header())
            .when(self.mission_scope.is_none(), |list| {
                list.child(self.render_tabs(window, cx))
            })
            .child(self.render_list(window, cx).w_full().flex_1().min_h_0());
        let narrow = window.bounds().size.width < px(INBOX_DETAIL_BREAKPOINT);
        let detail = self.render_detail(window, cx);
        // A question's project file opens beside it, or in its place when there is no room.
        let detail = self
            .file_preview
            .update(cx, |preview, cx| {
                preview.render_split(detail.into_any_element(), window, cx)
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
                .child(div().w_full().flex().justify_start().px_6().child(
                    link_action("inbox-back", "‹ Questions").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.close_detail(window, cx);
                            this.focus_visible_row(window, cx);
                            cx.notify();
                        },
                    )),
                ))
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
