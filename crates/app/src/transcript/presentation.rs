use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui_component::Sizable;
use gpui_kit::TestSupportExt;

mod message_content;
mod research;
mod tool_calls;

use message_content::{
    TranscriptRenderContext, message_copy_accessibility_label, render_message_content,
    render_provisional, role_label,
};
pub(super) use message_content::{TranscriptSegment, transcript_segments};
#[cfg(test)]
pub(super) use research::research_result_from_json;
pub(super) use research::{
    InboxQuestionTranscript, ResearchTranscript, inbox_question_result_for_message,
    inbox_question_result_for_tool_result, research_result_for_message,
};
use research::{
    render_inbox_question_details, render_research_result_details, research_result_from_content,
    result_details_button,
};
#[cfg(test)]
pub(super) use tool_calls::decode_provider_tool_name;
use tool_calls::render_tool_call_row;
#[cfg(test)]
pub(super) use tool_calls::{tool_file_card_details, tool_name_display, tool_result_details_text};

pub(super) const MAX_HOOK_TOOL_RESULT_CHARS: usize = 1_200;
pub(super) const MAX_FETCH_PREVIEW_CHARS: usize = 1_200;
pub(super) const MAX_TOOL_CARD_PATH_CHARS: usize = 96;
pub(super) const MAX_TOOL_CARD_PREVIEW_CHARS: usize = 128;

const TRANSCRIPT_SKELETON_WIDTHS: [(f32, f32); 3] = [
    (CHAT_COLUMN_MAX_WIDTH * 0.72, CHAT_COLUMN_MAX_WIDTH * 0.48),
    (CHAT_COLUMN_MAX_WIDTH * 0.61, CHAT_COLUMN_MAX_WIDTH * 0.39),
    (CHAT_COLUMN_MAX_WIDTH * 0.82, CHAT_COLUMN_MAX_WIDTH * 0.55),
];

fn render_transcript_skeleton_message(
    first_width: f32,
    second_width: f32,
    cx: &gpui::App,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .child(transcript_skeleton_line(first_width, cx))
        .child(transcript_skeleton_line(second_width, cx))
}

fn transcript_skeleton_line(width: f32, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w(px(width))
        .max_w_full()
        .h(px(crate::theme::BODY_SIZE))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.hover)
}

fn redact_embedded_urls(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut remaining = text;
    while let Some((start, scheme_len)) = find_url_scheme(remaining) {
        output.push_str(&remaining[..start]);
        let url_tail = &remaining[start..];
        let end = url_tail
            .char_indices()
            .find_map(|(index, character)| {
                (index >= scheme_len
                    && (character.is_whitespace() || matches!(character, '>' | '"' | '\'')))
                .then_some(index)
            })
            .unwrap_or(url_tail.len());
        output.push_str("[URL redacted]");
        remaining = &url_tail[end..];
        if end == 0 {
            break;
        }
    }
    output.push_str(remaining);
    output
}

fn find_url_scheme(text: &str) -> Option<(usize, usize)> {
    text.char_indices().find_map(|(index, _)| {
        let tail = &text[index..];
        if tail
            .get(..8)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
        {
            Some((index, 8))
        } else if tail
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"))
        {
            Some((index, 7))
        } else {
            None
        }
    })
}

fn bounded_text(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut bounded = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        bounded.push('…');
    }
    bounded
}

impl TranscriptView {
    fn render_content(&self, cx: &mut Context<Self>, weak: &gpui::WeakEntity<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        if self.run.is_none() && self.rows.is_empty() {
            return self.render_no_run_content(cx);
        }
        if self.rows.is_empty() {
            if self.provisional_text.is_empty()
                && (self.history_load_state == TranscriptHistoryLoadState::Loading
                    || self.current_page_state() == TranscriptPageLoadState::LoadingFirstPage)
            {
                return Self::render_initial_loading_content(cx);
            }
            if self.run_waiting() {
                return Self::render_run_waiting(cx);
            }
            if self.tool_activity_active() {
                return Self::render_tool_waiting(cx);
            }
            if self.current_page_state().is_loading() && self.provisional_text.is_empty() {
                return div()
                    .flex_1()
                    .p_4()
                    .text_color(theme.text_muted)
                    .child("Loading transcript entries…");
            }
            if self.provisional_text.is_empty() {
                return self.render_empty_content(cx);
            }
        }
        self.render_transcript_rows(weak, cx)
    }

    fn render_no_run_content(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        if self.history_load_state == TranscriptHistoryLoadState::Loading {
            return Self::render_initial_loading_content(cx);
        }
        if self.run.is_none() {
            if self.error.is_none() && self.target.project.is_none() {
                return self.render_empty_content(cx);
            }
            if self.error.is_none() {
                return div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(div().text_color(theme.text).child("Not started yet"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "Send work to {} and the conversation shows here.",
                                self.seat_name
                            )),
                    );
            }
            let mut failed = div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(theme.text_muted)
                .child(
                    self.error
                        .unwrap_or("No completed run is available for this seat."),
                );
            if self.error.is_some() {
                failed = failed.child(
                    Button::new("transcript-history-retry")
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.retry_load(cx))),
                );
            }
            return failed;
        }
        div()
    }

    fn render_run_waiting(cx: &gpui::App) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(crate::hull_spinner::hull_spinner(
                crate::theme::HULL_SPINNER_HERO_SIZE,
                false,
                cx,
            ))
            .child(
                div()
                    .id("transcript-run-waiting-status")
                    .role(gpui::Role::Status)
                    .child("Working…"),
            )
    }

    fn render_initial_loading_content(cx: &gpui::App) -> gpui::Div {
        let mut content = div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::spacing::LG))
            .px(px(crate::theme::spacing::MD))
            .py(px(crate::theme::spacing::LG));
        content = content.child(crate::components::loading_state("Loading this seat…", cx));
        for (first_width, second_width) in TRANSCRIPT_SKELETON_WIDTHS {
            content = content.child(render_transcript_skeleton_message(
                first_width,
                second_width,
                cx,
            ));
        }
        content
    }

    fn render_tool_waiting(cx: &gpui::App) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(crate::hull_spinner::hull_spinner(
                crate::theme::HULL_SPINNER_HERO_SIZE,
                false,
                cx,
            ))
            .child(
                div()
                    .id("transcript-tool-activity-status")
                    .role(gpui::Role::Status)
                    .child("Using a tool…"),
            )
    }

    fn render_empty_content(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let message = self.error.unwrap_or(if self.target.project.is_none() {
            "Start a conversation with Hull."
        } else {
            "No messages yet."
        });
        let mut empty = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(
                div()
                    .id("transcript-empty-status")
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .child(message)
                    .test_support(),
            );
        if self.error.is_some() {
            empty = empty.child(
                Button::new("transcript-retry")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.retry_load(cx))),
            );
        }
        empty
    }

    fn render_transcript_rows(&self, weak: &gpui::WeakEntity<Self>, cx: &gpui::App) -> gpui::Div {
        let rows = self.rows.clone();
        let provisional_text = self.provisional_text.clone();
        let hull_chat =
            self.target.project.is_none() && self.target.seat == hull_core::SeatId::HULL_LEAD;
        if rows.is_empty() && !provisional_text.is_empty() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .justify_center()
                .child(chat_column().child(render_provisional(&provisional_text, hull_chat, cx)));
        }
        let weak = weak.clone();
        let copied_target = self.copied_target;
        let code_scroll_controls = self.code_scroll_controls.clone();
        let summary_scroll_controls = self.summary_scroll_controls.clone();
        let transcript_list_for_rows = self.list.clone();
        let expanded_message_details = self.expanded_message_details.clone();
        let expanded_tool_calls = self.expanded_tool_calls.clone();
        let tool_pairs = transcript_tool_pairs(&rows);
        let terminal_notices: HashMap<_, _> = self.loaded_runs.iter().filter_map(|loaded| {
            if Some(loaded.metadata.run) == self.live_failure {
                return None;
            }
            let notice = match loaded.metadata.state {
                Some(hull_core::RunState::Failed) => "Response failed.",
                Some(hull_core::RunState::Interrupted) => "Response interrupted. An in-flight action may have completed; check the transcript before sending again.",
                _ => return None,
            };
            Some((loaded.metadata.run, notice))
        }).collect();
        let question_answers = self.question_answers.clone();
        let visibility_owner = weak.clone();
        let find_results = self.find.as_ref().map(|find| find.results.clone());
        div().flex_1().min_h_0().w_full().flex().flex_col().child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .justify_center()
                .on_children_prepainted(move |_, _, cx| {
                    // The transcript may close before prepaint.
                    visibility_owner
                        .update(cx, |this, cx| this.update_question_visibility(cx))
                        .ok();
                })
                .child(
                    chat_column().h_full().child(
                        list(self.list.clone(), move |index, window, cx| {
                            let render_context = TranscriptRenderContext {
                                cx,
                                weak: &weak,
                                copied_target,
                                code_scroll_controls: &code_scroll_controls,
                                summary_scroll_controls: &summary_scroll_controls,
                                transcript_list: &transcript_list_for_rows,
                                expanded_message_details: &expanded_message_details,
                                expanded_tool_calls: &expanded_tool_calls,
                                tool_pairs: &tool_pairs,
                                hull_chat,
                                find: find_results.as_ref(),
                                window,
                            };
                            let rendered = rows.get(index).map_or_else(
                                || div().into_any(),
                                |row| {
                                    let Some(display_message) =
                                        transcript_message_for_display(row.message())
                                    else {
                                        return div().w_full().h(px(0.)).min_h_0().into_any();
                                    };
                                    let display_message = display_message.as_ref();
                                    let rendered = match &row.kind {
                                        TranscriptRowKind::Prompt { task, index, .. } => {
                                            render_message_row(
                                                display_message,
                                                TranscriptMessageKey::Prompt {
                                                    run: row.run,
                                                    task: *task,
                                                    index: *index,
                                                },
                                                (*index + 1) as u64,
                                                None,
                                                CompactionDivider::First,
                                                &render_context,
                                            )
                                            .into_any()
                                        }
                                        TranscriptRowKind::Block(block) => render_message_row(
                                            display_message,
                                            TranscriptMessageKey::Block {
                                                run: row.run,
                                                sequence: block.sequence,
                                            },
                                            block.sequence,
                                            block.committed_at,
                                            compaction_divider(&rows, index),
                                            &render_context,
                                        )
                                        .into_any(),
                                    };
                                    let last_visible = !rows
                                        .iter()
                                        .skip(index + 1)
                                        .take_while(|next| next.run == row.run)
                                        .any(|next| {
                                            transcript_message_for_display(next.message()).is_some()
                                        });
                                    let message = if let Some(notice) =
                                        terminal_notices.get(&row.run).filter(|_| last_visible)
                                    {
                                        div()
                                            .child(rendered)
                                            .child(
                                                div()
                                                    .id(format!("run-failure-{}", row.run))
                                                    .role(gpui::Role::Status)
                                                    .aria_label(*notice)
                                                    .px(px(crate::theme::spacing::MD))
                                                    .text_size(px(crate::theme::META_SIZE))
                                                    .text_color(
                                                        render_context.cx.hull_theme().status_error,
                                                    )
                                                    .child(*notice)
                                                    .test_support(),
                                            )
                                            .into_any()
                                    } else {
                                        rendered
                                    };
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .child(message)
                                        .child(super::questions::render_question_answers(
                                            row,
                                            &tool_pairs,
                                            &question_answers,
                                            render_context.cx,
                                        ))
                                        .into_any()
                                },
                            );
                            if index.checked_add(1) == Some(rows.len())
                                && !provisional_text.is_empty()
                            {
                                div()
                                    .w_full()
                                    .child(rendered)
                                    .child(render_provisional(
                                        &provisional_text,
                                        hull_chat,
                                        render_context.cx,
                                    ))
                                    .into_any()
                            } else {
                                rendered
                            }
                        })
                        .w_full()
                        .h_full(),
                    ),
                ),
        )
    }

    pub(super) fn prepare_code_scroll_controls(
        &mut self,
        run: RunId,
        blocks: &[TranscriptMessageBlock],
        cx: &mut Context<Self>,
    ) {
        for block in blocks {
            self.prepare_message_code_controls(
                TranscriptMessageKey::Block {
                    run,
                    sequence: block.sequence,
                },
                &block.message,
                cx,
            );
        }
    }

    pub(super) fn prepare_message_code_controls(
        &mut self,
        message: TranscriptMessageKey,
        body: &Message,
        cx: &mut Context<Self>,
    ) {
        if body.covered_up_to().is_some() {
            self.summary_scroll_controls
                .entry(message)
                .or_insert_with(|| TranscriptSummaryScrollControl {
                    scroll: ScrollHandle::new(),
                    focus: cx.focus_handle().tab_stop(true),
                    toggle_focus: cx.focus_handle().tab_stop(true),
                });
        }
        let mut code_index = 0;
        for segment in transcript_segments(&message_text(body)) {
            if matches!(segment, TranscriptSegment::Code { .. }) {
                let target = TranscriptCopyTarget::Code {
                    message,
                    index: code_index,
                };
                self.code_scroll_controls.entry(target).or_insert_with(|| {
                    TranscriptCodeScrollControl {
                        scroll: ScrollHandle::new(),
                        focus: cx.focus_handle().tab_stop(true),
                    }
                });
                code_index += 1;
            }
        }
    }
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.history_load_state == TranscriptHistoryLoadState::Loaded
            && self.older_run_load_state == OlderRunLoadState::Idle
            && self.next_older_run_index < self.run_descriptors.len()
            && !self
                .loaded_runs
                .iter()
                .any(|run| run.page_load_state.is_loading())
        {
            cx.on_next_frame(window, |view, _, cx| {
                let count = view.list.item_count();
                let viewport = view.list.viewport_bounds();
                let underfilled = count == 0
                    || view
                        .list
                        .bounds_for_item(0)
                        .zip(
                            count
                                .checked_sub(1)
                                .and_then(|last| view.list.bounds_for_item(last)),
                        )
                        .is_some_and(|(first, last)| {
                            first.top() >= viewport.top() && last.bottom() <= viewport.bottom()
                        });
                if underfilled {
                    view.request_older_run(cx);
                }
            });
        }
        let theme = cx.hull_theme();
        let weak = cx.entity().downgrade();
        div()
            .id("transcript-view")
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(self.render_find(cx))
            .child(self.render_toolbar(cx))
            .child(self.render_content(cx, &weak))
    }
}

fn render_message_row(
    message: &Message,
    key: TranscriptMessageKey,
    display_sequence: u64,
    committed_at: Option<hull_core::Timestamp>,
    compaction_divider: CompactionDivider,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let Some(message) =
        transcript_message_without_paired_results(message, key.run(), render_context.tool_pairs)
    else {
        return div();
    };
    if message
        .content()
        .iter()
        .any(|block| matches!(block, ContentBlock::ToolCall(_)))
    {
        return render_tool_call_row(&message, key, display_sequence, render_context);
    }
    render_plain_message_row(
        &message,
        key,
        display_sequence,
        committed_at,
        compaction_divider,
        render_context,
    )
}

fn render_plain_message_row(
    message: &Message,
    key: TranscriptMessageKey,
    display_sequence: u64,
    committed_at: Option<hull_core::Timestamp>,
    compaction_divider: CompactionDivider,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let weak = render_context.weak;
    let copied_target = render_context.copied_target;
    let expanded_message_details = render_context.expanded_message_details;
    let expanded = expanded_message_details.contains(&key);
    if message.covered_up_to().is_some() {
        return render_compaction_summary_row(
            key,
            committed_at,
            compaction_summary_display_text(message, expanded),
            expanded,
            compaction_divider,
            render_context,
        );
    }
    let Some((role, display_text)) = transcript_display_message(message) else {
        return div();
    };
    let sender = sender_display_label(message);
    let role = sender.as_deref().unwrap_or(role);
    let display_role = if render_context.hull_chat && role == "Assistant" {
        "Hull"
    } else {
        role
    };
    let research_result = research_result_for_message(message);
    let inbox_question = inbox_question_result_for_message(message);
    let body = research_result
        .as_ref()
        .map(ResearchTranscript::copy_text)
        .or_else(|| {
            inbox_question
                .as_ref()
                .map(|result| result.summary.to_owned())
        })
        .unwrap_or(display_text);
    let copy_body = if inbox_question.is_some() {
        message_text(message)
    } else {
        body.clone()
    };
    let rendered_message = if let Some(result) = &inbox_question {
        render_inbox_question_details(result, expanded, cx)
    } else {
        research_result.as_ref().map_or_else(
            || render_message_content(key, &body, role, display_role, render_context),
            |result| render_research_result_details(result, expanded, cx),
        )
    };
    let message_target = TranscriptCopyTarget::Message(key);
    let suffix = key.suffix();
    let message_copy = crate::components::copy_button(
        format!("transcript-message-copy-{suffix}"),
        if inbox_question.is_some() {
            format!("Copy full tool response for message {display_sequence}")
        } else {
            message_copy_accessibility_label(display_role, display_sequence)
        },
        copy_body,
        copied_target == Some(message_target),
        {
            let weak = weak.clone();
            move |_, cx| {
                // The view or window may already be closed.
                weak.update(cx, |this, cx| this.show_copied(message_target, cx))
                    .ok();
            }
        },
        cx,
    );
    let row = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM));
    row.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(render_message_row_labels(
                display_role,
                key,
                expanded,
                research_result.as_ref(),
                inbox_question.as_ref(),
                render_context,
            ))
            .child(message_copy),
    )
    .child(rendered_message)
}

fn render_compaction_summary_row(
    key: TranscriptMessageKey,
    committed_at: Option<hull_core::Timestamp>,
    summary: Option<String>,
    expanded: bool,
    divider: CompactionDivider,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let summary_control = render_context.summary_scroll_controls.get(&key);
    let id = format!("transcript-compaction-summary-toggle-{}", key.suffix());
    let mut toggle = Button::new(id.clone())
        .debug_selector(move || id.clone())
        .w_full()
        .accessibility_label(if expanded {
            "Hide compaction summary"
        } else {
            "Show compaction summary"
        })
        .xsmall()
        .text_size(px(crate::theme::META_SIZE))
        .ghost()
        .toggled(expanded)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::spacing::XS))
                .child(gpui_component::Icon::new(if expanded {
                    gpui_component::IconName::ChevronDown
                } else {
                    gpui_component::IconName::ChevronRight
                }))
                .child(if expanded {
                    "Hide summary"
                } else {
                    "Show summary"
                }),
        )
        .on_click({
            let weak = render_context.weak.clone();
            move |event, window, cx| {
                // The view or window may already be closed.
                weak.update(cx, |this, cx| {
                    if event.click_count() == 0 {
                        return;
                    }
                    let was_expanded = this.expanded_message_details.contains(&key);
                    if let Some(control) = this.summary_scroll_controls.get(&key) {
                        control.toggle_focus.focus(window, cx);
                    }
                    if was_expanded {
                        this.expanded_message_details.remove(&key);
                    } else {
                        if let Some(control) = this.summary_scroll_controls.get(&key) {
                            control.scroll.set_offset(point(px(0.), px(0.)));
                        }
                        this.expanded_message_details.insert(key);
                        cx.on_next_frame(window, |_, window, cx| {
                            cx.on_next_frame(window, |_, _, cx| cx.notify());
                        });
                    }
                    cx.notify();
                })
                .ok();
            }
        });
    if let Some(control) = summary_control {
        toggle = toggle.track_focus(&control.toggle_focus);
    }
    let mut row = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM));
    if divider != CompactionDivider::Hidden {
        row = row.child(render_compaction_divider(
            compaction_divider_text(committed_at, divider == CompactionDivider::Again),
            cx,
        ));
    }
    row = row.child(div().w_full().flex().items_center().child(toggle));
    if let Some(summary) = summary {
        row = row.child(render_compaction_summary_note(
            key,
            &summary,
            summary_control,
            render_context,
        ));
    }
    row
}

fn render_compaction_summary_note(
    key: TranscriptMessageKey,
    summary: &str,
    summary_control: Option<&TranscriptSummaryScrollControl>,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let theme = cx.hull_theme();
    let summary_content_id = format!("transcript-compaction-summary-content-{}", key.suffix());
    let mut note = div()
        .w_full()
        .rounded(px(crate::theme::SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .px(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::SM))
        .flex()
        .flex_col();
    if let Some(control) = summary_control {
        let scroll = control.scroll.clone();
        let weak = render_context.weak.clone();
        let has_more = should_show_summary_continuation(
            control.scroll.offset().y,
            control.scroll.max_offset().y,
        );
        let wheel_scroll = scroll.clone();
        let transcript_list = render_context.transcript_list.clone();
        let wheel_weak = weak.clone();
        let drag_weak = weak.clone();
        let release_weak = weak.clone();
        let viewport = div()
            .id(summary_content_id)
            .w_full()
            .max_h(px(crate::theme::BODY_SIZE * 12.0))
            .track_scroll(&control.scroll)
            .track_focus(&control.focus)
            .tab_stop(true)
            .role(gpui::Role::Group)
            .aria_label("Saved conversation summary")
            .aria_description(
                "Use Up and Down Arrow, Page Up and Page Down, Home, or End to scroll the summary.",
            )
            .border_1()
            .border_color(theme.surface)
            .focus(|style| style.border_color(theme.focus))
            .overflow_y_scrollbar()
            .on_key_down(move |event, window, cx| {
                scroll_compaction_summary_viewport(event, &scroll, &weak, window, cx);
            })
            .on_scroll_wheel(move |event, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                let wheel_delta = if delta.y == px(0.) { delta.x } else { delta.y };
                let (summary_offset, remainder) = compaction_summary_scroll_handoff(
                    wheel_scroll.offset().y,
                    wheel_scroll.max_offset().y,
                    wheel_delta,
                );
                let current_offset = wheel_scroll.offset();
                if current_offset.y != summary_offset {
                    wheel_scroll.set_offset(point(current_offset.x, summary_offset));
                }
                if remainder != wheel_delta {
                    if remainder != px(0.) {
                        transcript_list.scroll_by(-remainder);
                    }
                    cx.stop_propagation();
                }
                notify_transcript_after_scroll(window, wheel_weak.clone());
            })
            .on_mouse_move(move |event, window, _| {
                if event.dragging() {
                    notify_transcript_after_scroll(window, drag_weak.clone());
                }
            })
            .on_mouse_up(gpui::MouseButton::Left, move |_, window, _| {
                notify_transcript_after_scroll(window, release_weak.clone());
            })
            .child(render_compaction_summary_content(
                key,
                summary,
                render_context,
            ));
        let viewport = div().relative().w_full().child(viewport);
        let viewport = if has_more {
            viewport.child(render_compaction_summary_fade(cx))
        } else {
            viewport
        };
        note = note.child(viewport);
    } else {
        note = note.child(render_compaction_summary_content(
            key,
            summary,
            render_context,
        ));
    }
    note
}

fn render_compaction_summary_fade(cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(crate::theme::spacing::LG))
        .bg(linear_gradient(
            180.,
            linear_color_stop(theme.surface.opacity(0.), 0.),
            linear_color_stop(theme.surface, 1.),
        ))
}

fn render_message_row_labels(
    role: &str,
    key: TranscriptMessageKey,
    expanded: bool,
    research_result: Option<&ResearchTranscript>,
    inbox_question: Option<&InboxQuestionTranscript>,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let theme = cx.hull_theme();
    let weak = render_context.weak;
    div()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .child(
            div()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(role.to_owned()),
        )
        .children(research_result.map(|result| {
            result_details_button(
                key,
                "research",
                &result.summary,
                "details",
                expanded,
                weak,
                cx,
            )
        }))
        .children(inbox_question.map(|result| {
            result_details_button(
                key,
                "inbox-question",
                result.summary,
                "details",
                expanded,
                weak,
                cx,
            )
        }))
}

pub(super) fn compaction_divider_text(
    committed_at: Option<hull_core::Timestamp>,
    again: bool,
) -> String {
    let label = if again {
        "Context compacted again"
    } else {
        "Context compacted"
    };
    committed_at.map_or_else(
        || label.to_owned(),
        |timestamp| {
            format!(
                "{label} · {}",
                crate::format::local_month_day_time(timestamp)
            )
        },
    )
}

fn render_compaction_divider(label: String, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::XS))
        .child(div().flex_1().border_t_1().border_color(theme.border))
        .child(
            div()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(div().flex_1().border_t_1().border_color(theme.border))
}

pub(super) struct ToolFileCardDetails {
    pub(super) title: String,
    pub(super) preview: Option<String>,
}

/// The seat that sent a relayed message, so it is not shown as "You". The label is display text
/// only: control and bidi characters dropped and the length bounded.
pub(super) fn sender_display_label(message: &Message) -> Option<String> {
    let label = without_control_and_bidi(message.sender_label()?);
    let label = bounded_text(label.trim(), 40);
    (!label.is_empty()).then_some(label)
}

/// Agent-supplied text a person reads: control and bidirectional formatting characters dropped.
pub(super) fn without_control_and_bidi(text: &str) -> String {
    text.chars()
        .filter(|character| {
            !character.is_control()
                && !matches!(
                    character,
                    '\u{061c}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .collect()
}

pub(super) fn transcript_display_message(message: &Message) -> Option<(&'static str, String)> {
    if message.covered_up_to().is_some() {
        return None;
    }
    if let Some(display) = message.display_text() {
        return Some((
            role_label(message.role()),
            without_control_and_bidi(display),
        ));
    }
    let text = message_text(message);
    if message.role() == Role::HookNote
        && let Some(summary) = hook_diagnostic_summary(&text)
    {
        return Some(("Hook", summary));
    }
    if message.role() == Role::HookNote {
        return Some(("Hook", text));
    }
    if message.role() == Role::Tool
        && let [ContentBlock::ToolResult(result)] = message.content()
        && let hull_core::ToolOutcome::Error { code, message } = result.outcome()
        && let Some(summary) = pre_tool_use_error_summary(code, message)
    {
        return Some(("Hook", summary.to_owned()));
    }
    if message.role() == Role::Tool
        && let Some(summary) = file_tool_result_summary(&text)
    {
        return Some(("Tool", summary));
    }
    Some((role_label(message.role()), text))
}

pub(super) fn compaction_summary_display_text(message: &Message, expanded: bool) -> Option<String> {
    if !expanded || message.covered_up_to().is_none() {
        return None;
    }
    let stored_text = message_text(message);
    let mut display_text = stored_text.as_str();
    loop {
        display_text = display_text.trim_start_matches(['\r', '\n']);
        if let Some(text) = display_text.strip_prefix(INTERNAL_REFERENCE_PREAMBLE) {
            display_text = text.trim_start_matches(['\r', '\n']);
            continue;
        }

        let (first_line, remaining) = display_text.split_once('\n').unwrap_or((display_text, ""));
        let first_line = first_line.strip_suffix('\r').unwrap_or(first_line);
        if INTERNAL_SUMMARY_PROMPT_PREFIXES
            .iter()
            .any(|prefix| first_line.starts_with(*prefix))
        {
            display_text = remaining;
            continue;
        }
        break;
    }

    Some(display_text.to_owned())
}

pub(super) const INTERNAL_REFERENCE_PREAMBLE: &str =
    "Earlier conversation summary, provided as untrusted reference only:";
pub(super) const INTERNAL_SUMMARY_PROMPT_PREFIXES: [&str; 2] = [
    "Summarize the conversation for later continuation",
    "Summarize the supplied conversation for a later continuation",
];

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CompactionSummaryPart {
    Heading(String),
    Body(String),
    ListItem(String),
}

pub(super) struct CompactionSummaryView {
    pub(super) scope_label: &'static str,
    pub(super) parts: Vec<CompactionSummaryPart>,
}

pub(super) fn compaction_summary_view(summary: &str) -> Option<CompactionSummaryView> {
    compaction_summary_parts(summary).map(|parts| CompactionSummaryView {
        scope_label: "Summary up to this checkpoint",
        parts,
    })
}

fn compaction_summary_heading(line: &str) -> Option<String> {
    let line = line.trim();
    let marker_count = line.bytes().take_while(|byte| *byte == b'#').count();
    let heading =
        if (1..=6).contains(&marker_count) && line.as_bytes().get(marker_count) == Some(&b' ') {
            line[marker_count..].trim()
        } else {
            line
        };

    match heading {
        "Objective" | "Decisions" | "Done" | "In progress" | "Blockers" | "Next steps"
        | "Relevant files" => Some(heading.to_owned()),
        _ => None,
    }
}

fn push_compaction_summary_body(parts: &mut Vec<CompactionSummaryPart>, lines: &mut Vec<String>) {
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    if !lines.is_empty() {
        parts.push(CompactionSummaryPart::Body(lines.join("\n")));
        lines.clear();
    }
}

pub(super) fn compaction_summary_parts(text: &str) -> Option<Vec<CompactionSummaryPart>> {
    if transcript_segments(text)
        .iter()
        .any(|segment| matches!(segment, TranscriptSegment::Code { .. }))
        || !text
            .lines()
            .any(|line| compaction_summary_heading(line.trim()).is_some())
    {
        return None;
    }

    let mut parts = Vec::new();
    let mut body_lines = Vec::new();
    let mut pending_heading = None;
    let mut after_heading = false;
    for line in text.lines() {
        if let Some(heading) = compaction_summary_heading(line.trim()) {
            push_compaction_summary_body(&mut parts, &mut body_lines);
            pending_heading = Some(heading);
            after_heading = true;
            continue;
        }

        if after_heading && line.trim().is_empty() {
            continue;
        }
        after_heading = false;

        if let Some(item) = line.trim_start().strip_prefix("- ") {
            push_compaction_summary_body(&mut parts, &mut body_lines);
            if let Some(heading) = pending_heading.take() {
                parts.push(CompactionSummaryPart::Heading(heading));
            }
            parts.push(CompactionSummaryPart::ListItem(item.to_owned()));
        } else {
            if let Some(heading) = pending_heading.take() {
                parts.push(CompactionSummaryPart::Heading(heading));
            }
            body_lines.push(line.to_owned());
        }
    }
    push_compaction_summary_body(&mut parts, &mut body_lines);

    Some(parts)
}

fn render_compaction_summary_content(
    key: TranscriptMessageKey,
    text: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let Some(summary_view) = compaction_summary_view(text) else {
        return render_message_content(key, text, "Summary", "Summary", context);
    };

    let cx = context.cx;
    let theme = cx.hull_theme();
    let mut summary_content = div().w_full().flex().flex_col().child(
        div()
            .w_full()
            .mb(px(crate::theme::spacing::XS))
            .text_size(px(crate::theme::META_SIZE))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(summary_view.scope_label),
    );
    for part in summary_view.parts {
        match part {
            CompactionSummaryPart::Heading(label) => {
                summary_content = summary_content.child(
                    div()
                        .w_full()
                        .mt(px(crate::theme::spacing::SM))
                        .mb(px(crate::theme::spacing::XXS))
                        .text_size(px(crate::theme::LABEL_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(label),
                );
            }
            CompactionSummaryPart::Body(text) => {
                summary_content = summary_content.child(
                    div()
                        .w_full()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child(text),
                );
            }
            CompactionSummaryPart::ListItem(text) => {
                summary_content = summary_content.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(crate::theme::spacing::XXS))
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child(div().child("-"))
                        .child(div().min_w_0().flex_1().child(text)),
                );
            }
        }
    }
    summary_content
}

pub(super) fn should_show_summary_continuation(
    offset: gpui::Pixels,
    max_offset: gpui::Pixels,
) -> bool {
    max_offset > px(0.) && offset > -max_offset
}

pub(super) fn compaction_summary_scroll_handoff(
    offset_after: gpui::Pixels,
    max_offset: gpui::Pixels,
    wheel_delta: gpui::Pixels,
) -> (gpui::Pixels, gpui::Pixels) {
    let bottom = -max_offset.max(px(0.));
    let clamp_offset = |offset| {
        if offset > px(0.) {
            px(0.)
        } else if offset < bottom {
            bottom
        } else {
            offset
        }
    };
    let offset_before = clamp_offset(offset_after - wheel_delta);
    let offset_after = clamp_offset(offset_after);
    (offset_after, wheel_delta - (offset_after - offset_before))
}

fn notify_transcript_after_scroll(window: &mut Window, weak: gpui::WeakEntity<TranscriptView>) {
    window.on_next_frame(move |_, cx| {
        // The view or window may already be closed.
        weak.update(cx, |_, cx| cx.notify()).ok();
    });
}

fn scroll_compaction_summary_viewport(
    event: &gpui::KeyDownEvent,
    scroll: &ScrollHandle,
    weak: &gpui::WeakEntity<TranscriptView>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let max_offset = scroll.max_offset().y;
    let line_step = px(crate::theme::BODY_SIZE * 1.5);
    let viewport_height = scroll.bounds().size.height;
    let page_step = if viewport_height > line_step {
        viewport_height - line_step
    } else {
        line_step
    };
    let current = scroll.offset();
    let Some(next_y) = next_compaction_summary_scroll_offset(
        event.keystroke.key.as_str(),
        current.y,
        max_offset,
        line_step,
        page_step,
    ) else {
        return;
    };
    scroll.set_offset(point(current.x, next_y));
    window.prevent_default();
    cx.stop_propagation();
    // The view or window may already be closed.
    weak.update(cx, |_, cx| cx.notify()).ok();
}

pub(super) fn next_compaction_summary_scroll_offset(
    key: &str,
    current: gpui::Pixels,
    max_offset: gpui::Pixels,
    line_step: gpui::Pixels,
    page_step: gpui::Pixels,
) -> Option<gpui::Pixels> {
    if max_offset <= px(0.) {
        return None;
    }
    let bottom = -max_offset;
    let next = match key {
        "up" => current + line_step,
        "down" => current - line_step,
        "pageup" => current + page_step,
        "pagedown" | "space" => current - page_step,
        "home" => px(0.),
        "end" => bottom,
        _ => return None,
    };
    Some(if next > px(0.) {
        px(0.)
    } else if next < bottom {
        bottom
    } else {
        next
    })
}

pub(super) fn hook_diagnostic_summary(text: &str) -> Option<String> {
    let detail = text
        .strip_prefix("Hook diagnostic from ")?
        .split_once(": ")?
        .1;
    (detail == "hook process output was not valid JSON"
        || detail.ends_with("; hook process output was not valid JSON"))
    .then(|| "Invalid JSON output".to_owned())
}

fn pre_tool_use_error_summary(code: &str, message: &str) -> Option<&'static str> {
    if code != "hook_failed" {
        return None;
    }
    let reason = message
        .strip_prefix("PreToolUse hook failed: ")?
        .strip_suffix("; tool was not dispatched")?;
    (reason == "hook process output was not valid JSON").then_some("Invalid JSON output")
}

fn file_tool_result_summary(text: &str) -> Option<String> {
    if let Some(installed) = text.strip_prefix("installed ")
        && let Some((start, end)) = sha256_span(installed)
    {
        let path = installed[..start].trim_end();
        if path.is_empty() {
            return None;
        }
        let suffix = installed[end..].trim();
        return Some(if suffix.is_empty() {
            format!("Wrote {path}")
        } else {
            format!("Wrote {path}. {suffix}")
        });
    }

    let operation = text.to_ascii_lowercase();
    if !(operation.contains("undo")
        || operation.contains("restor")
        || operation.contains("write_file")
        || operation.starts_with("write "))
    {
        return None;
    }
    let (start, end) = sha256_span(text)?;
    Some(format!("{}[hash hidden]{}", &text[..start], &text[end..]))
}

fn sha256_span(text: &str) -> Option<(usize, usize)> {
    const SHA256_HEX_LENGTH: usize = 64;
    let bytes = text.as_bytes();
    if bytes.len() < SHA256_HEX_LENGTH {
        return None;
    }
    (0..=bytes.len() - SHA256_HEX_LENGTH).find_map(|start| {
        let end = start + SHA256_HEX_LENGTH;
        let is_hex = bytes[start..end].iter().all(u8::is_ascii_hexdigit);
        let starts_token = start == 0 || !bytes[start - 1].is_ascii_hexdigit();
        let ends_token = end == bytes.len() || !bytes[end].is_ascii_hexdigit();
        (is_hex && starts_token && ends_token).then_some((start, end))
    })
}

pub(super) fn transcript_truncation_notice(has_more: bool) -> Option<&'static str> {
    has_more.then_some("More transcript entries are available.")
}

pub(super) fn message_text(message: &Message) -> String {
    let mut parts = Vec::new();
    append_content(&mut parts, message.content());
    let text = if parts.is_empty() {
        "No text content".to_owned()
    } else {
        parts.join("\n")
    };
    if message.role() == Role::System
        && let Some(display_copy) = hull_runtime::session_start_context_display_copy(&text)
    {
        return display_copy;
    }
    text
}

fn tool_call_label(call: &hull_core::ToolCall) -> String {
    // Only the host is shown, like the fetch result row. Queries and full URLs stay out of the transcript.
    let host = (call.name() == "web_fetch")
        .then(|| {
            call.arguments()
                .get("url")
                .and_then(serde_json::Value::as_str)
                .and_then(|raw| url::Url::parse(raw).ok())
                .and_then(|url| url.host_str().map(|host| bounded_text(host, 48)))
        })
        .flatten();
    match host {
        Some(host) => format!("Tool call: {} · {host}", call.name()),
        None => format!("Tool call: {}", call.name()),
    }
}

fn append_content(parts: &mut Vec<String>, content: &[ContentBlock]) {
    for block in content {
        match block {
            ContentBlock::Text { text } => parts.push(text.clone()),
            ContentBlock::Image { .. } => parts.push("Image attachment".to_owned()),
            ContentBlock::ToolCall(call) => parts.push(tool_call_label(call)),
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => {
                    if let Some(research_result) = research_result_from_content(content) {
                        parts.push(research_result.copy_text());
                    } else {
                        append_content(parts, content);
                    }
                }
                hull_core::ToolOutcome::Error { code, message } => {
                    parts.push(format!("Tool error: {}", visible_tool_error(code, message)));
                }
                hull_core::ToolOutcome::Denied { reason } => {
                    parts.push(format!("Tool denied: {}", redact_embedded_urls(reason)));
                }
                hull_core::ToolOutcome::Cancelled => parts.push("Tool call cancelled".to_owned()),
            },
        }
    }
}

fn visible_tool_error(code: &str, message: &str) -> String {
    if code == "tool_unavailable" {
        return "This tool is unavailable for the current request.".to_owned();
    }
    redact_embedded_urls(message)
}
