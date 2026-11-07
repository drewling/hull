use super::*;

impl TranscriptView {
    fn render_content(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
        weak: &gpui::WeakEntity<Self>,
    ) -> gpui::Div {
        if self.run.is_none() && self.rows.is_empty() {
            return self.render_no_run_content(theme, cx);
        }
        if self.rows.is_empty() {
            if self.run_waiting() {
                return Self::render_run_waiting(theme);
            }
            if self.tool_activity_active() {
                return Self::render_tool_waiting(theme);
            }
            if self.current_page_state().is_loading() && self.provisional_text.is_empty() {
                return div()
                    .flex_1()
                    .p_4()
                    .text_color(theme.text_muted)
                    .child("Loading transcript entries…");
            }
            if self.provisional_text.is_empty() {
                return self.render_empty_content(theme, cx);
            }
        }
        self.render_transcript_rows(theme, weak)
    }

    fn render_no_run_content(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        if self.history_load_state == TranscriptHistoryLoadState::Loading {
            return div()
                .flex_1()
                .p_4()
                .text_size(px(crate::theme::META_SIZE))
                .child(crate::components::loading_state(
                    "Loading transcript history…",
                    theme,
                ));
        }
        if self.run.is_none() {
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
                .child(self.error.unwrap_or(if self.history_lookup_allowed {
                    "No completed run is available for this seat."
                } else {
                    "No transcript is available because this seat has no current run."
                }));
            if self.error.is_some() && self.history_lookup_allowed {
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

    fn render_run_waiting(theme: &Theme) -> gpui::Div {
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
                theme,
                false,
            ))
            .child(
                div()
                    .id("transcript-run-waiting-status")
                    .role(gpui::Role::Status)
                    .child("Working…"),
            )
    }

    fn render_tool_waiting(theme: &Theme) -> gpui::Div {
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
                theme,
                false,
            ))
            .child(
                div()
                    .id("transcript-tool-activity-status")
                    .role(gpui::Role::Status)
                    .child("Using a tool…"),
            )
    }

    fn render_empty_content(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut empty = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(self.error.unwrap_or("No transcript entries yet."));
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

    fn render_transcript_rows(&self, theme: &Theme, weak: &gpui::WeakEntity<Self>) -> gpui::Div {
        let rows = self.rows.clone();
        let hook_call_ids = transcript_hook_call_ids(&rows);
        let provisional_text = self.provisional_text.clone();
        let row_theme = *theme;
        let weak = weak.clone();
        let copied_target = self.copied_target;
        let code_scroll_controls = self.code_scroll_controls.clone();
        let summary_scroll_controls = self.summary_scroll_controls.clone();
        let transcript_list_for_rows = self.list.clone();
        let expanded_message_details = self.expanded_message_details.clone();
        let expanded_tool_calls = self.expanded_tool_calls.clone();
        let tool_pairs = transcript_tool_pairs(&rows);
        let mut content = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                chat_column().child(
                    list(self.list.clone(), move |index, window, _| {
                        let render_context = TranscriptRenderContext {
                            theme: &row_theme,
                            weak: &weak,
                            copied_target,
                            code_scroll_controls: &code_scroll_controls,
                            summary_scroll_controls: &summary_scroll_controls,
                            transcript_list: &transcript_list_for_rows,
                            expanded_message_details: &expanded_message_details,
                            expanded_tool_calls: &expanded_tool_calls,
                            tool_pairs: &tool_pairs,
                            window,
                        };
                        rows.get(index).map_or_else(
                            || div().into_any(),
                            |row| {
                                let Some(display_message) =
                                    transcript_message_for_display(row.message(), &hook_call_ids)
                                else {
                                    return div().w_full().h(px(0.)).min_h_0().into_any();
                                };
                                let display_message = display_message.as_ref();
                                match &row.kind {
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
                                }
                            },
                        )
                    })
                    .w_full()
                    .h_full(),
                ),
            );
        if !provisional_text.is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(render_provisional(&provisional_text, &row_theme)),
            );
        }
        content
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
            if matches!(segment, TranscriptSegment::Code(_)) {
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let weak = cx.entity().downgrade();
        div()
            .id("transcript-view")
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(self.render_toolbar(&theme, cx))
            .child(self.render_content(&theme, cx, &weak))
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
    let theme = render_context.theme;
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
        render_inbox_question_details(result, expanded, theme)
    } else {
        research_result.as_ref().map_or_else(
            || render_message_content(key, &body, role, render_context),
            |result| render_research_result_details(result, expanded, theme),
        )
    };
    let message_target = TranscriptCopyTarget::Message(key);
    let suffix = key.suffix();
    let message_copy = crate::components::copy_button(
        format!("transcript-message-copy-{suffix}"),
        if inbox_question.is_some() {
            format!("Copy full tool response for message {display_sequence}")
        } else {
            message_copy_accessibility_label(role, display_sequence)
        },
        copy_body,
        copied_target == Some(message_target),
        theme,
        {
            let weak = weak.clone();
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.show_copied(message_target, cx));
            }
        },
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
                role,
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
    let theme = render_context.theme;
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
                let _ = weak.update(cx, |this, cx| {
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
                });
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
            theme,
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
    let theme = render_context.theme;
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
            viewport.child(render_compaction_summary_fade(theme))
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

fn render_compaction_summary_fade(theme: &Theme) -> gpui::Div {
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
    role: &'static str,
    key: TranscriptMessageKey,
    expanded: bool,
    research_result: Option<&ResearchTranscript>,
    inbox_question: Option<&InboxQuestionTranscript>,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let theme = render_context.theme;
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
                .child(role),
        )
        .children(research_result.map(|result| {
            result_details_button(
                key,
                "research",
                &result.summary,
                "details",
                expanded,
                theme,
                weak,
            )
        }))
        .children(inbox_question.map(|result| {
            result_details_button(
                key,
                "inbox-question",
                result.summary,
                "full response",
                expanded,
                theme,
                weak,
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

fn render_compaction_divider(label: String, theme: &Theme) -> gpui::Div {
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

fn render_tool_call_row(
    message: &Message,
    key: TranscriptMessageKey,
    display_sequence: u64,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let plain_content = message
        .content()
        .iter()
        .filter(|block| !matches!(block, ContentBlock::ToolCall(_)))
        .cloned()
        .collect::<Vec<_>>();
    let mut row = div().w_full().flex().flex_col();
    if !plain_content.is_empty() {
        let plain = Message::new(message.id(), message.role(), plain_content);
        row = row.child(render_plain_message_row(
            &plain,
            key,
            display_sequence,
            None,
            CompactionDivider::First,
            render_context,
        ));
    }
    for call in message.content().iter().filter_map(|block| match block {
        ContentBlock::ToolCall(call) => Some(call),
        ContentBlock::Text { .. } | ContentBlock::Image { .. } | ContentBlock::ToolResult(_) => {
            None
        }
    }) {
        row = row.child(render_tool_call_card(call, key, render_context));
    }
    row
}

fn render_tool_call_card(
    call: &hull_core::ToolCall,
    message_key: TranscriptMessageKey,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let theme = render_context.theme;
    let call_key = (message_key, call.id());
    let expanded = render_context.expanded_tool_calls.contains(&call_key);
    let result = render_context
        .tool_pairs
        .results
        .get(&(message_key.run(), call.id()));
    let is_hook_tool = call.name().starts_with("hull_hook.");
    if is_hook_tool && result.is_none() {
        return div().w_full().h(px(0.)).min_h_0();
    }
    let (tool_name, host_name) = tool_call_card_name(call.name());
    let file_details = tool_file_card_details(call, result);
    let (status, status_color) = tool_call_status(result, theme);
    let id = format!(
        "transcript-tool-call-{}-{}",
        message_key.suffix(),
        call.id()
    );
    let weak = render_context.weak.clone();
    let name = if let Some(details) = &file_details {
        details.title.clone()
    } else if let Some(host) = host_name {
        format!("{host} · {tool_name}")
    } else {
        tool_name
    };
    let mut card = div()
        .w_full()
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::XS))
        .child(
            Button::new(id.clone())
                .debug_selector(move || id.clone())
                .w_full()
                .ghost()
                .selected(expanded)
                .accessibility_label(format!(
                    "{} details for {name}, status {status}",
                    if expanded { "Hide" } else { "Show" }
                ))
                .tooltip(if expanded {
                    "Hide tool details"
                } else {
                    "Show tool details"
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::SM))
                        .child(gpui_component::Icon::new(if expanded {
                            gpui_component::IconName::ChevronDown
                        } else {
                            gpui_component::IconName::ChevronRight
                        }))
                        .child(render_tool_card_title(
                            &name,
                            file_details
                                .as_ref()
                                .and_then(|details| details.preview.as_deref()),
                            theme,
                        ))
                        .child(
                            div()
                                .text_size(px(crate::theme::META_SIZE))
                                .text_color(status_color)
                                .child(status),
                        ),
                )
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if !this.expanded_tool_calls.remove(&call_key) {
                            this.expanded_tool_calls.insert(call_key);
                        }
                        cx.notify();
                    });
                }),
        );
    if expanded {
        let details = if is_hook_tool {
            hook_tool_result_details_text(result)
        } else {
            tool_result_details_text(result)
        };
        if !details.is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .pl(px(crate::theme::spacing::LG))
                    .pb(px(crate::theme::spacing::SM))
                    .child(render_tool_detail_section("Result", &details, theme)),
            );
        }
    }
    card
}

fn render_tool_card_title(name: &str, preview: Option<&str>, theme: &Theme) -> gpui::Div {
    let title = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .text_left()
        .text_size(px(crate::theme::META_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(div().min_w_0().text_ellipsis().child(name.to_owned()));

    if let Some(preview) = preview {
        title.child(
            div()
                .min_w_0()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.text_muted)
                .text_ellipsis()
                .child(preview.to_owned()),
        )
    } else {
        title
    }
}

fn tool_call_status(result: Option<&ToolResult>, theme: &Theme) -> (&'static str, gpui::Rgba) {
    match result.map(ToolResult::outcome) {
        Some(hull_core::ToolOutcome::Success { .. }) => ("Done", theme.status_running),
        Some(hull_core::ToolOutcome::Error { code, .. }) if code == "tool_unavailable" => {
            ("Unavailable", theme.status_error)
        }
        Some(hull_core::ToolOutcome::Error { .. }) => ("Failed", theme.status_error),
        Some(hull_core::ToolOutcome::Denied { .. }) => ("Blocked", theme.status_human),
        Some(hull_core::ToolOutcome::Unknown { .. }) => ("Unavailable", theme.status_waiting),
        Some(hull_core::ToolOutcome::Cancelled) => ("Cancelled", theme.text_muted),
        None => ("Running", theme.status_waiting),
    }
}

fn render_tool_detail_section(label: &str, text: &str, theme: &Theme) -> gpui::Div {
    let content = div()
        .w_full()
        .max_h(px(crate::theme::META_SIZE * 14.0))
        .overflow_y_scrollbar()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(theme.bg)
        .px(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::XS))
        .text_color(theme.text)
        .child(text.to_owned());
    let content = content.text_size(px(crate::theme::BODY_SIZE));
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .child(
            div()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(label.to_owned()),
        )
        .child(content)
}

pub(super) fn tool_result_details_text(result: Option<&ToolResult>) -> String {
    let Some(result) = result else {
        return "Still waiting for the tool result.".to_owned();
    };
    if let Some(inbox_question) = inbox_question_result_for_tool_result(result) {
        let details = format!("{}\n{}", inbox_question.summary, inbox_question.details);
        let redacted = redact_embedded_urls(&details);
        return bounded_text(&redacted, MAX_HOOK_TOOL_RESULT_CHARS);
    }
    let details = match result.outcome() {
        hull_core::ToolOutcome::Success { content } => {
            if let Some(research_result) = research_result_from_content(content) {
                research_result.copy_text()
            } else {
                let mut parts = Vec::new();
                append_content(&mut parts, content);
                if parts.is_empty() {
                    "Completed without output".to_owned()
                } else {
                    parts.join("\n")
                }
            }
        }
        hull_core::ToolOutcome::Error { code, message } => {
            format!("Error: {}", visible_tool_error(code, message))
        }
        hull_core::ToolOutcome::Denied { .. } => {
            tool_denial_message(result).unwrap_or_else(|| "Tool denied".to_owned())
        }
        hull_core::ToolOutcome::Unknown { reason } => format!("Unavailable: {reason}"),
        hull_core::ToolOutcome::Cancelled => "Tool call was cancelled.".to_owned(),
    };
    let redacted = redact_embedded_urls(&details);
    bounded_text(&redacted, MAX_HOOK_TOOL_RESULT_CHARS)
}

pub(super) fn hook_tool_result_details_text(result: Option<&ToolResult>) -> String {
    let Some(result) = result else {
        return tool_result_details_text(None);
    };
    let text = match result.outcome() {
        hull_core::ToolOutcome::Success { content } => {
            if let Some(research_result) = research_result_from_content(content) {
                research_result.copy_text()
            } else {
                content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } if !text.trim().is_empty() => {
                            Some(text.as_str())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        hull_core::ToolOutcome::Error { code, message } => {
            let message = visible_tool_error(code, message);
            if message.trim().is_empty() {
                return String::new();
            }
            format!("Error: {message}")
        }
        hull_core::ToolOutcome::Denied { reason } => {
            if reason.trim().is_empty() {
                return String::new();
            }
            format!("Tool denied: {reason}")
        }
        hull_core::ToolOutcome::Unknown { reason } => {
            if reason.trim().is_empty() {
                return String::new();
            }
            format!("Unavailable: {reason}")
        }
        hull_core::ToolOutcome::Cancelled => return String::new(),
    };
    if text.trim().is_empty() || text == "Completed without output" {
        return String::new();
    }
    let bounded = bounded_text(&text, MAX_HOOK_TOOL_RESULT_CHARS);
    bounded_text(&redact_embedded_urls(&bounded), MAX_HOOK_TOOL_RESULT_CHARS)
}

pub(super) fn tool_denial_message(result: &ToolResult) -> Option<String> {
    match result.outcome() {
        hull_core::ToolOutcome::Denied { reason } => {
            Some(format!("Tool denied: {}", redact_embedded_urls(reason)))
        }
        _ => None,
    }
}

pub(super) fn decode_provider_tool_name(name: &str) -> Option<String> {
    if name.starts_with("hull_hook.") {
        return Some(name.to_owned());
    }
    let Some(encoded) = name.strip_prefix("hull_") else {
        return Some(name.to_owned());
    };
    if encoded.len() % 2 != 0 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().as_chunks::<2>().0 {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|decoded| !decoded.is_empty() && !decoded.chars().any(char::is_control))
}

pub(super) fn tool_call_card_name(name: &str) -> (String, Option<String>) {
    if name.starts_with("hull_hook.") {
        ("Result".to_owned(), None)
    } else {
        tool_name_display(name)
    }
}

pub(super) struct ToolFileCardDetails {
    pub(super) title: String,
    pub(super) preview: Option<String>,
}

pub(super) fn tool_file_card_details(
    call: &hull_core::ToolCall,
    result: Option<&ToolResult>,
) -> Option<ToolFileCardDetails> {
    let decoded_name = decode_provider_tool_name(call.name())?;
    let (action, is_write) = match decoded_name.as_str() {
        "project.read_file" => ("Read", false),
        "project.write_file" => ("Write", true),
        _ => return None,
    };
    let raw_path = call.arguments().get("path")?.as_str()?;
    if raw_path.chars().any(char::is_control) {
        return None;
    }
    let path = hull_core::ProjectRelativePath::new(raw_path.to_owned()).ok()?;
    let path = bounded_text(
        &redact_embedded_urls(path.as_str()),
        MAX_TOOL_CARD_PATH_CHARS,
    );
    if path.is_empty() {
        return None;
    }

    let is_success = result
        .is_some_and(|result| matches!(result.outcome(), hull_core::ToolOutcome::Success { .. }));
    let title = if is_write && is_success {
        format!("Wrote {path}")
    } else {
        format!("{action} {path}")
    };
    let content = if !is_success {
        None
    } else if is_write {
        call.arguments()
            .get("content")
            .and_then(serde_json::Value::as_str)
    } else {
        result.and_then(|result| match result.outcome() {
            hull_core::ToolOutcome::Success { content } => content.iter().find_map(|block| {
                if let ContentBlock::Text { text } = block {
                    Some(text.as_str())
                } else {
                    None
                }
            }),
            _ => None,
        })
    };
    let preview = content
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| {
            let lines = if is_write {
                Some(text.lines().count())
            } else {
                read_file_preview_line_count(text)
            }?;
            let line_label = if lines == 1 { "line" } else { "lines" };
            Some(bounded_text(
                &format!("{lines} {line_label}"),
                MAX_TOOL_CARD_PREVIEW_CHARS,
            ))
        });

    Some(ToolFileCardDetails { title, preview })
}

fn read_file_preview_line_count(text: &str) -> Option<usize> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Some(text.lines().count());
    };
    let Some(object) = value.as_object() else {
        return Some(text.lines().count());
    };
    if object
        .get("consistency")
        .and_then(serde_json::Value::as_str)
        != Some("observed_content_not_atomic_snapshot")
    {
        return Some(text.lines().count());
    }

    let complete = object
        .get("complete")
        .and_then(serde_json::Value::as_bool)?;
    let has_more = object
        .get("has_more")
        .and_then(serde_json::Value::as_bool)?;
    if !complete || has_more {
        return None;
    }
    object
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(|page_text| page_text.lines().count())
}

pub(super) fn tool_name_display(name: &str) -> (String, Option<String>) {
    let Some(decoded) = decode_provider_tool_name(name) else {
        return ("Unknown tool".to_owned(), None);
    };
    let (host, name) = decoded
        .split_once('.')
        .map_or((None, decoded.as_str()), |(host, name)| {
            (Some(host.to_owned()), name)
        });
    let display = name
        .split(['_', '-'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if display.is_empty() {
        ("Unknown tool".to_owned(), None)
    } else {
        (display, host)
    }
}

struct TranscriptRenderContext<'a> {
    theme: &'a Theme,
    weak: &'a gpui::WeakEntity<TranscriptView>,
    copied_target: Option<TranscriptCopyTarget>,
    code_scroll_controls: &'a HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    summary_scroll_controls: &'a HashMap<TranscriptMessageKey, TranscriptSummaryScrollControl>,
    transcript_list: &'a ListState,
    expanded_message_details: &'a HashSet<TranscriptMessageKey>,
    expanded_tool_calls: &'a HashSet<(TranscriptMessageKey, ToolCallId)>,
    tool_pairs: &'a TranscriptToolPairs,
    window: &'a Window,
}

const MAX_RESEARCH_RESULTS: usize = 20;
const MAX_RESEARCH_TEXT_CHARS: usize = 480;
pub(super) const MAX_FETCH_PREVIEW_CHARS: usize = 1_200;
pub(super) const MAX_HOOK_TOOL_RESULT_CHARS: usize = 1_200;
pub(super) const MAX_TOOL_CARD_PATH_CHARS: usize = 96;
pub(super) const MAX_TOOL_CARD_PREVIEW_CHARS: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ResearchTranscript {
    pub(super) summary: String,
    pub(super) details: Vec<String>,
}

impl ResearchTranscript {
    pub(super) fn copy_text(&self) -> String {
        std::iter::once(self.summary.clone())
            .chain(self.details.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(super) fn research_result_for_message(message: &Message) -> Option<ResearchTranscript> {
    let [ContentBlock::ToolResult(result)] = message.content() else {
        return None;
    };
    let hull_core::ToolOutcome::Success { content } = result.outcome() else {
        return None;
    };
    research_result_from_content(content)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct InboxQuestionTranscript {
    pub(super) summary: &'static str,
    pub(super) details: String,
}

pub(super) fn inbox_question_result_for_message(
    message: &Message,
) -> Option<InboxQuestionTranscript> {
    if message.role() != Role::Tool {
        return None;
    }
    let [ContentBlock::ToolResult(result)] = message.content() else {
        return None;
    };
    inbox_question_result_for_tool_result(result)
}

fn inbox_question_result_for_tool_result(result: &ToolResult) -> Option<InboxQuestionTranscript> {
    let hull_core::ToolOutcome::Success { content } = result.outcome() else {
        return None;
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        return None;
    };
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let object = value.as_object()?;
    let decision_id = object
        .get("decision_id")
        .and_then(serde_json::Value::as_str)?;
    if decision_id.is_empty()
        || object.get("outcome").and_then(serde_json::Value::as_str) != Some("recorded")
    {
        return None;
    }

    let details = serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.clone());
    Some(InboxQuestionTranscript {
        summary: "Inbox question recorded",
        details,
    })
}

fn research_result_from_content(content: &[ContentBlock]) -> Option<ResearchTranscript> {
    let [ContentBlock::Text { text }] = content else {
        return None;
    };
    research_result_from_json(text)
}

pub(super) fn research_result_from_json(text: &str) -> Option<ResearchTranscript> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let object = value.as_object()?;
    let status = object.get("status").and_then(serde_json::Value::as_str);

    research_search_result_from_object(object, status)
        .or_else(|| research_fetch_result_from_object(object, status))
}

fn research_search_result_from_object(
    object: &serde_json::Map<String, serde_json::Value>,
    status: Option<&str>,
) -> Option<ResearchTranscript> {
    let status = status?;
    let is_search_result = object.contains_key("query")
        && object
            .get("content_notice")
            .and_then(serde_json::Value::as_str)
            .is_some()
        && object
            .get("attempts")
            .and_then(serde_json::Value::as_array)
            .is_some()
        && object
            .get("results")
            .and_then(serde_json::Value::as_array)
            .is_some();
    if !is_search_result {
        return None;
    }

    let results = object
        .get("results")
        .and_then(serde_json::Value::as_array)?;
    let (mut details, result_count) = research_search_result_details(results);
    let summary = research_search_result_summary(status, result_count, &mut details);
    Some(ResearchTranscript { summary, details })
}

fn research_search_result_details(results: &[serde_json::Value]) -> (Vec<String>, usize) {
    let mut details = Vec::new();
    let mut result_count = 0;
    for result in results.iter().take(MAX_RESEARCH_RESULTS) {
        let Some(result) = result.as_object() else {
            continue;
        };
        let title = result
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map(|value| bounded_text(&redact_embedded_urls(value), MAX_RESEARCH_TEXT_CHARS))
            .unwrap_or_default();
        let provider = result
            .get("provider")
            .and_then(serde_json::Value::as_str)
            .map(|value| bounded_text(&redact_embedded_urls(value), 40))
            .unwrap_or_default();
        let snippet = result
            .get("snippet")
            .and_then(serde_json::Value::as_str)
            .map(|value| bounded_text(&redact_embedded_urls(value), MAX_RESEARCH_TEXT_CHARS))
            .unwrap_or_default();
        if title.is_empty() && provider.is_empty() && snippet.is_empty() {
            continue;
        }
        result_count += 1;
        if !title.is_empty() {
            details.push(title);
        }
        if !provider.is_empty() {
            details.push(format!("Source: {provider}"));
        }
        if !snippet.is_empty() {
            details.push(snippet);
        }
    }

    (details, result_count)
}

fn research_search_result_summary(
    status: &str,
    result_count: usize,
    details: &mut Vec<String>,
) -> String {
    let summary = match status {
        "success" | "partial" if result_count > 0 => {
            format!(
                "Web search · {result_count} result{}",
                if result_count == 1 { "" } else { "s" }
            )
        }
        "empty" | "success" | "partial" => "Web search · no results".to_owned(),
        _ => "Web search unavailable".to_owned(),
    };
    if details.is_empty() {
        details.push(match status {
            "unavailable" => "Search is unavailable. No results are available.".to_owned(),
            "partial" => "Some sources were unavailable, and no results were returned.".to_owned(),
            status if status != "empty" && status != "success" => {
                "The saved search status is unavailable.".to_owned()
            }
            _ => "No results were found.".to_owned(),
        });
    } else if status == "partial" {
        details.insert(
            0,
            "Partial results. Some sources were unavailable.".to_owned(),
        );
    } else if !matches!(status, "empty" | "success" | "unavailable") {
        details.insert(
            0,
            "Search status is unavailable. Saved results follow.".to_owned(),
        );
    }
    summary
}

fn research_fetch_result_from_object(
    object: &serde_json::Map<String, serde_json::Value>,
    status: Option<&str>,
) -> Option<ResearchTranscript> {
    let status = status?;
    let is_fetch_result = [
        "original_url",
        "final_url",
        "retrieved_at",
        "content_type",
        "markdown",
    ]
    .into_iter()
    .all(|field| {
        object
            .get(field)
            .and_then(serde_json::Value::as_str)
            .is_some()
    }) && object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .is_some()
        && object
            .get("redirects")
            .and_then(serde_json::Value::as_array)
            .is_some();
    if !is_fetch_result {
        return None;
    }

    let content_type = object
        .get("content_type")
        .and_then(serde_json::Value::as_str)
        .map(|value| bounded_text(&redact_embedded_urls(value), 80))
        .unwrap_or_default();
    let markdown = object
        .get("markdown")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if status != "ok" {
        return Some(ResearchTranscript {
            summary: "Web fetch unavailable".to_owned(),
            details: vec!["The fetched page result is unavailable.".to_owned()],
        });
    }
    let preview = bounded_text(&redact_embedded_urls(markdown), MAX_FETCH_PREVIEW_CHARS);
    let mut details = Vec::new();
    if !content_type.is_empty() {
        details.push(format!("Content type: {content_type}"));
    }
    details.push(if preview.is_empty() {
        "The fetched page had no readable text.".to_owned()
    } else {
        preview
    });
    if object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        details.push("The fetched page content was truncated.".to_owned());
    }
    Some(ResearchTranscript {
        summary: "Web fetch".to_owned(),
        details,
    })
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

fn result_details_button(
    key: TranscriptMessageKey,
    id_prefix: &str,
    summary: &str,
    details_label: &str,
    expanded: bool,
    theme: &Theme,
    weak: &gpui::WeakEntity<TranscriptView>,
) -> Button {
    let id = format!("transcript-{id_prefix}-toggle-{}", key.suffix());
    Button::new(id.clone())
        .debug_selector(move || id.clone())
        .label(summary.to_owned())
        .accessibility_label(format!(
            "{} {details_label} for {summary}",
            if expanded { "Hide" } else { "Show" },
        ))
        .small()
        .ghost()
        .toggled(expanded)
        .selected(expanded)
        .when(expanded, |button| button.bg(theme.selected))
        .font_family("monospace")
        .on_click({
            let weak = weak.clone();
            move |event, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if event.click_count() == 0 {
                        return;
                    }
                    let was_expanded = this.expanded_message_details.contains(&key);
                    if was_expanded {
                        this.expanded_message_details.remove(&key);
                    } else {
                        this.expanded_message_details.insert(key);
                    }
                    cx.notify();
                });
            }
        })
}

fn render_inbox_question_details(
    result: &InboxQuestionTranscript,
    expanded: bool,
    theme: &Theme,
) -> gpui::Div {
    let mut content = div().w_full();
    if expanded {
        content = content.child(
            div()
                .w_full()
                .rounded(px(crate::theme::CONTROL_RADIUS))
                .bg(theme.raised)
                .px(px(crate::theme::spacing::MD))
                .py(px(crate::theme::spacing::SM))
                .font_family("monospace")
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text)
                .child(result.details.clone()),
        );
    }
    content
}

fn render_research_result_details(
    result: &ResearchTranscript,
    expanded: bool,
    theme: &Theme,
) -> gpui::Div {
    let details = &result.details;
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS));
    if expanded {
        for (index, line) in details.iter().enumerate() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(if index == 0 {
                        crate::theme::BODY_SIZE
                    } else {
                        crate::theme::META_SIZE
                    }))
                    .text_color(if index == 0 {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(line.clone()),
            );
        }
    }
    content
}

fn render_message_content(
    key: TranscriptMessageKey,
    body: &str,
    role: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let mut message_content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::SM));
    let mut code_index = 0;
    let mut text_index = 0;
    let key_suffix = key.suffix();
    for segment in transcript_segments(body) {
        match segment {
            TranscriptSegment::Text(text) if !text.is_empty() && role == "Assistant" => {
                message_content =
                    message_content.child(div().w_full().child(crate::components::markdown_text(
                        format!("transcript-markdown-{key_suffix}-{text_index}"),
                        text,
                        context.theme,
                        false,
                    )));
                text_index += 1;
            }
            TranscriptSegment::Text(text) if !text.is_empty() => {
                message_content = message_content.child(
                    div()
                        .w_full()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(if role == "Summary" {
                            context.theme.text_muted
                        } else {
                            context.theme.text
                        })
                        .child(text),
                );
            }
            TranscriptSegment::Text(_) => {}
            TranscriptSegment::Code(code) => {
                message_content =
                    message_content.child(render_code_block(key, code_index, code, role, context));
                code_index += 1;
            }
        }
    }
    message_content
}

fn render_code_block(
    key: TranscriptMessageKey,
    code_index: usize,
    code: String,
    role: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let suffix = key.suffix();
    let target = TranscriptCopyTarget::Code {
        message: key,
        index: code_index,
    };
    let copied = context.copied_target == Some(target);
    let id = format!("transcript-code-copy-{suffix}-{code_index}");
    let copy_action = crate::components::copy_button(
        id,
        code_copy_accessibility_label(role, code_index),
        code.clone(),
        copied,
        context.theme,
        {
            let weak = context.weak.clone();
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.show_copied(target, cx));
            }
        },
    );
    let scroll = context.code_scroll_controls.get(&target);
    let code_view = render_code_viewport(key, code_index, role, code, scroll, context);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .bg(context.theme.raised)
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(crate::theme::META_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(context.theme.text_muted)
                        .child("Code"),
                )
                .child(copy_action),
        )
        .child(code_view)
}

fn code_region_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Code block {} from {role}", code_index + 1)
}

fn render_code_viewport(
    key: TranscriptMessageKey,
    code_index: usize,
    role: &str,
    code: String,
    control: Option<&TranscriptCodeScrollControl>,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let suffix = key.suffix();
    let viewport = div()
        .id(format!("transcript-code-scroll-{suffix}-{code_index}"))
        .w_full()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .whitespace_nowrap()
        .text_size(px(crate::theme::BODY_SIZE))
        .font_family("monospace")
        .text_color(context.theme.text);
    let viewport = if let Some(control) = control {
        let focus = &control.focus;
        let border_color = if focus.is_focused(context.window) {
            context.theme.focus
        } else {
            context.theme.border
        };
        let scroll_handle = control.scroll.clone();
        viewport
            .track_scroll(&control.scroll)
            .track_focus(focus)
            .tab_stop(true)
            .role(gpui::Role::Group)
            .aria_label(code_region_accessibility_label(role, code_index))
            .aria_description("Use Left and Right Arrow keys to scroll this code block.")
            .border_1()
            .border_color(border_color)
            .on_key_down(move |event, window, cx| {
                scroll_code_viewport(event, &scroll_handle, window, cx);
            })
            .child(code)
            .into_any_element()
    } else {
        viewport.child(code).into_any_element()
    };
    div().w_full().child(viewport)
}

fn scroll_code_viewport(
    event: &gpui::KeyDownEvent,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let max_offset = scroll.max_offset().x;
    if max_offset <= px(0.) {
        return;
    }
    let current = scroll.offset();
    let Some(next_x) = next_code_scroll_offset(
        event.keystroke.key.as_str(),
        current.x,
        max_offset,
        px(crate::theme::BODY_SIZE * 4.),
    ) else {
        return;
    };
    scroll.set_offset(point(next_x, current.y));
    window.prevent_default();
    cx.stop_propagation();
}

fn next_code_scroll_offset(
    key: &str,
    current: gpui::Pixels,
    max_offset: gpui::Pixels,
    step: gpui::Pixels,
) -> Option<gpui::Pixels> {
    let leftmost = -max_offset;
    match key {
        "left" => {
            let next = current + step;
            Some(if next > px(0.) { px(0.) } else { next })
        }
        "right" => {
            let next = current - step;
            Some(if next < leftmost { leftmost } else { next })
        }
        "home" => Some(px(0.)),
        "end" => Some(leftmost),
        _ => None,
    }
}

fn message_copy_accessibility_label(role: &str, sequence: u64) -> String {
    format!("Copy message {sequence} from {role}")
}

fn code_copy_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Copy code block {} from {role}", code_index + 1)
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum TranscriptSegment {
    Text(String),
    Code(String),
}

pub(super) fn transcript_segments(text: &str) -> Vec<TranscriptSegment> {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut segments = Vec::new();
    let mut plain_text = String::new();
    let mut index = 0;

    while index < lines.len() {
        let Some((marker, fence_length)) = opening_fence(lines[index]) else {
            plain_text.push_str(lines[index]);
            index += 1;
            continue;
        };

        let mut code = String::new();
        let mut closing = index + 1;
        while closing < lines.len() && !closing_fence(lines[closing], marker, fence_length) {
            code.push_str(lines[closing]);
            closing += 1;
        }
        if closing == lines.len() {
            plain_text.push_str(&lines[index..].concat());
            break;
        }

        if !plain_text.is_empty() {
            segments.push(TranscriptSegment::Text(std::mem::take(&mut plain_text)));
        }
        if code.ends_with("\r\n") {
            code.truncate(code.len() - 2);
        } else if code.ends_with('\n') {
            code.truncate(code.len() - 1);
        }
        segments.push(TranscriptSegment::Code(code));
        index = closing + 1;
    }

    if !plain_text.is_empty() {
        segments.push(TranscriptSegment::Text(plain_text));
    }
    if segments.is_empty() {
        segments.push(TranscriptSegment::Text(text.to_owned()));
    }
    segments
}

fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let line = line.trim_end_matches('\n').trim_end_matches('\r');
    let indentation = line.bytes().take_while(|byte| *byte == b' ').count();
    if indentation > 3 {
        return None;
    }
    let remainder = &line[indentation..];
    let marker = *remainder.as_bytes().first()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let fence_length = remainder.bytes().take_while(|byte| *byte == marker).count();
    if fence_length < 3 || (marker == b'`' && remainder[fence_length..].contains('`')) {
        return None;
    }
    Some((marker, fence_length))
}

fn closing_fence(line: &str, marker: u8, opening_length: usize) -> bool {
    let line = line.trim_end_matches('\n').trim_end_matches('\r');
    let indentation = line.bytes().take_while(|byte| *byte == b' ').count();
    if indentation > 3 {
        return false;
    }
    let remainder = &line[indentation..];
    let closing_length = remainder.bytes().take_while(|byte| *byte == marker).count();
    closing_length >= opening_length && remainder[closing_length..].trim().is_empty()
}

fn render_provisional(text: &str, theme: &Theme) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .px_4()
        .py_3()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("Assistant · responding"),
        )
        .child(
            div()
                .w_full()
                .text_size(px(13.))
                .text_color(theme.text)
                .child(text.to_owned()),
        )
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "System",
        Role::User => "You",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
    }
}

pub(super) fn transcript_display_message(message: &Message) -> Option<(&'static str, String)> {
    if message.covered_up_to().is_some() {
        return None;
    }
    let text = message_text(message);
    if let Some(summary) = hook_event_summary(message.role(), &text) {
        return Some(("Hook", summary));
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

#[derive(Debug, PartialEq, Eq)]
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
        .any(|segment| matches!(segment, TranscriptSegment::Code(_)))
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
        return render_message_content(key, text, "Summary", context);
    };

    let theme = context.theme;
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
        let _ = weak.update(cx, |_, cx| cx.notify());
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
    let _ = weak.update(cx, |_, cx| cx.notify());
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

pub(super) fn hook_event_summary(role: Role, text: &str) -> Option<String> {
    if role == Role::Assistant
        && let Some(name) = text.strip_prefix("Tool call: ")
        && let Some(name) = decode_provider_tool_name(name)
        && let Some(event) = name.strip_prefix("hull_hook.")
    {
        return Some(event.to_owned());
    }
    if role == Role::Tool
        && let Some(rest) = text.strip_prefix("Tool error: exit_status: ")
        && let Some((status, _)) = rest.split_once('\n')
    {
        // Hook process output, which the Tool denied row already explains.
        let code = status
            .strip_prefix("Some(")
            .and_then(|s| s.strip_suffix(')'));
        return Some(match code {
            Some(code) => format!("Exited with code {code}"),
            None => "Ended without an exit code".to_owned(),
        });
    }
    if role != Role::System {
        return None;
    }

    if let Some(detail) = text.strip_prefix("Hook diagnostic from ")
        && let Some((_, detail)) = detail.split_once(": ")
        && let Some((event, command)) = detail.split_once(" hook '")
    {
        let end = command
            .rfind("' failed")
            .or_else(|| command.rfind("' timed out"))?;
        let action = if event == "PreToolUse" {
            "Blocked"
        } else {
            "Failed"
        };
        return Some(format!("{action}: {}", &command[..end]));
    }

    for (prefix, event) in [
        ("hull_hook.UserPromptSubmitComplete:", "UserPromptSubmit"),
        ("hull_hook.SessionStartComplete:", "SessionStart"),
    ] {
        if let Some(status) = text.strip_prefix(prefix).map(str::trim) {
            let action = match status {
                "vetoed" => "Blocked",
                "failed" | "unknown" => "Failed",
                _ => "Completed",
            };
            return Some(format!("{action}: {event}"));
        }
    }

    text.strip_prefix("hull_hook.PreCompactContext:")
        .map(|_| "Context prepared: PreCompact".to_owned())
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
                hull_core::ToolOutcome::Unknown { reason } => {
                    parts.push(format!(
                        "Tool result unavailable: {}",
                        redact_embedded_urls(reason)
                    ));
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
