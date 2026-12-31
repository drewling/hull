use super::*;
use crate::components::focus_reveal_region;
use crate::components::{BOTTOM_FADE_HEIGHT, scroll_fade};
use crate::hull_spinner::LoaderMode;
use crate::shell::TITLEBAR_HEIGHT;
use crate::theme::ActiveHullTheme as _;
use gpui_component::IconName;
use gpui_kit::TestSupportExt;
use gpui_kit::base::text::{TextView, TextViewState};

mod credential_redaction;
pub(crate) mod message_content;
pub(crate) use message_content::code_scroll_bindings;
mod research;
mod thinking;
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
use thinking::{ThinkingRow, render_thinking_row};
pub(super) use tool_calls::{ToolGroups, background_shell_task};
use tool_calls::{render_live_thinking_step, render_thinking_step, render_tool_call_row};
#[cfg(test)]
pub(super) use tool_calls::{shell_result_text, tool_file_card_details, tool_result_details_text};

const COMPACTING_CONTEXT: &str = "Compacting context…";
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
        // Keep sentence punctuation with the surrounding prose, not the redacted URL.
        let redacted_end = url_tail[..end]
            .trim_end_matches([')', ']', '}', ',', ';', '.', '!', '?'])
            .len()
            .max(scheme_len);
        output.push_str("[URL redacted]");
        remaining = &url_tail[redacted_end..];
        if redacted_end == 0 {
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
            .get(..6)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https:"))
        {
            Some((index, 6))
        } else if tail
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http:"))
        {
            Some((index, 5))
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

// Keep the Markdown parser while the row is on screen. set_text appends only
// the new suffix and replaces the document when a different response arrives.
fn streaming_markdown(
    id: &'static str,
    text: &str,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::Entity<TextViewState> {
    let state = window.use_keyed_state(id, cx, |_, cx| TextViewState::markdown(text, cx));
    state.update(cx, |state, cx| state.set_text(text, cx));
    state
}

impl TranscriptView {
    fn render_content(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        weak: &gpui::WeakEntity<Self>,
        rail_gutter: bool,
    ) -> gpui::Div {
        if self.rows.is_empty() && self.data.runtime.compaction(self.target.seat).is_some() {
            return Self::render_waiting(
                LoaderMode::Compacting,
                "transcript-compaction-status",
                "Compacting context".into(),
                COMPACTING_CONTEXT.into(),
                cx,
            );
        }
        if self.run.is_none() && self.rows.is_empty() {
            return self.render_no_run_content(cx);
        }
        if self.rows.is_empty()
            && self.provisional_text.is_empty()
            && self.provisional_reasoning.is_empty()
        {
            let page_state = self.current_page_state();
            if self.history_load_state == TranscriptHistoryLoadState::Loading
                || page_state == TranscriptPageLoadState::LoadingFirstPage
            {
                return Self::render_initial_loading_content(cx);
            }
            if self.run_waiting() || self.tool_activity_active() {
                let description = self
                    .tool_activity
                    .as_ref()
                    .and_then(|activity| activity.description.clone());
                let label = description.as_deref().map_or_else(
                    || "Hull is working".to_owned(),
                    |text| format!("Hull: {text}"),
                );
                let (id, fallback) = if self.run_waiting() {
                    ("transcript-run-waiting-status", "Working…")
                } else {
                    ("transcript-tool-activity-status", "Using a tool…")
                };
                return Self::render_waiting(
                    LoaderMode::Working,
                    id,
                    label.into(),
                    description.unwrap_or_else(|| fallback.into()).into(),
                    cx,
                );
            }
            if page_state == TranscriptPageLoadState::LoadingNextPage {
                return div().flex_1().p_4().child(
                    crate::components::loading_state("Loading transcript entries…", cx)
                        .id("transcript-entries-loading")
                        .aria_label("Loading transcript entries…")
                        .test_support(),
                );
            }
            return self.render_empty_content(cx);
        }
        self.render_transcript_rows(window, weak, rail_gutter, cx)
    }

    fn render_no_run_content(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        if self.history_load_state == TranscriptHistoryLoadState::Loading {
            return Self::render_initial_loading_content(cx);
        }
        if self.run.is_none() {
            let Some(error) = self.error else {
                if self.target.project.is_none() {
                    return self.render_empty_content(cx);
                }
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
                            .text_size(px(crate::theme::META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "Send work to {} and the conversation shows here.",
                                self.seat_name
                            )),
                    );
            };
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(theme.text_muted)
                .child(div().id("transcript-no-run-error").child(
                    if self.history_lookup_allowed {
                        "Transcript unavailable."
                    } else {
                        error
                    },
                ));
        }
        div()
    }

    fn render_waiting(
        mode: LoaderMode,
        id: &'static str,
        label: gpui::SharedString,
        text: gpui::SharedString,
        cx: &gpui::App,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .text_color(theme.text_muted)
            .child(crate::hull_spinner::hull_spinner_for(
                mode,
                crate::hull_spinner::HULL_SPINNER_HERO_SIZE,
                false,
                cx,
            ))
            .child(
                div()
                    .id(id)
                    .role(gpui::Role::Status)
                    .aria_label(label)
                    .child(text)
                    .test_support(),
            )
    }

    fn render_initial_loading_content(cx: &gpui::App) -> gpui::Div {
        let mut column = chat_column()
            .flex()
            .flex_col()
            .gap(px(crate::theme::spacing::LG))
            .px(px(crate::theme::spacing::MD))
            .py(px(crate::theme::spacing::LG));
        column = column.child(
            crate::components::loading_status(
                "transcript-initial-loading",
                "Loading this seat…",
                cx,
            )
            .test_support(),
        );
        for (first_width, second_width) in TRANSCRIPT_SKELETON_WIDTHS {
            column = column.child(render_transcript_skeleton_message(
                first_width,
                second_width,
                cx,
            ));
        }
        div()
            .flex_1()
            .w_full()
            .flex()
            .justify_center()
            .child(column)
    }

    fn render_empty_content(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let message = if self.error.is_some() && self.history_lookup_allowed {
            "Transcript unavailable."
        } else if let Some(error) = self.error {
            error
        } else if self.fragment_progress().is_some() {
            "Loading a large message…"
        } else if self.target.project.is_none() {
            "Start a conversation with Hull."
        } else {
            "No messages yet."
        };
        div()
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
                    .when(self.error.is_none(), |status| {
                        status.role(gpui::Role::Status).aria_label(message)
                    })
                    .child(message)
                    .test_support(),
            )
    }

    fn render_transcript_rows(
        &self,
        window: &mut Window,
        weak: &gpui::WeakEntity<Self>,
        rail_gutter: bool,
        cx: &mut gpui::App,
    ) -> gpui::Div {
        let rows = self.rows.clone();
        let provisional_text = (!self.provisional_text.trim().is_empty()).then(|| {
            streaming_markdown(
                "transcript-provisional-markdown",
                &self.provisional_text,
                window,
                cx,
            )
        });
        let has_reasoning = !self.provisional_reasoning.is_empty();
        let live_thinking = self.live_thinking.state(&());
        let reasoning = (has_reasoning && live_thinking.is_some()).then(|| {
            streaming_markdown(
                "transcript-thinking-live-markdown",
                &self.provisional_reasoning,
                window,
                cx,
            )
        });
        let activity = self
            .tool_activity
            .as_ref()
            .filter(|activity| self.run == Some(activity.run));
        let compacting = self.data.runtime.compaction(self.target.seat).is_some();
        let activity_description = if compacting {
            Some(COMPACTING_CONTEXT.to_owned())
        } else {
            activity.and_then(|activity| activity.description.clone())
        };
        let activity_mode = if compacting {
            LoaderMode::Compacting
        } else {
            LoaderMode::Working
        };
        let retrying = activity_description.is_some()
            && activity
                .is_some_and(|activity| activity.phase == hull_runtime::ToolActivityPhase::Pending);
        let activity_visible = compacting
            || self.run_waiting()
            || activity.is_some_and(|activity| {
                activity.phase != hull_runtime::ToolActivityPhase::Finished
            });
        let quiet_tool = activity_description.is_none()
            && activity
                .is_some_and(|activity| activity.phase == hull_runtime::ToolActivityPhase::Active);
        // While reasoning arrives the Thinking row carries the loader, so no Working line repeats it.
        let thinking = has_reasoning
            && provisional_text.is_none()
            && activity_description.is_none()
            && !quiet_tool;
        let activity_visible = activity_visible && !thinking;
        let assistant_name =
            if self.target.project.is_none() && self.target.seat == self.data.hull_seat_id() {
                "Hull".to_owned()
            } else {
                let name = without_control_and_bidi(&self.seat_name);
                if name.trim().is_empty() {
                    "Seat".to_owned()
                } else {
                    name
                }
            };
        if rows.is_empty() && (provisional_text.is_some() || has_reasoning) {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .justify_center()
                .child(
                    chat_column()
                        .flex()
                        .flex_col()
                        .children(has_reasoning.then(|| {
                            render_thinking_row(
                                ThinkingRow::Live {
                                    arriving: thinking,
                                    stretched: false,
                                },
                                None,
                                reasoning.as_ref().map(TextView::new),
                                live_thinking,
                                weak,
                                cx,
                            )
                        }))
                        .children(
                            provisional_text
                                .as_ref()
                                .map(|text| render_provisional(text, &assistant_name, weak, cx)),
                        )
                        .when(activity_visible, |column| {
                            column.child(render_inline_activity(
                                activity_mode,
                                activity_description.clone(),
                                cx,
                            ))
                        }),
                );
        }
        let weak = weak.clone();
        let copied_target = self.copied.get();
        let code_scroll_controls = self.code_scroll_controls.clone();
        let list_state = self.list.clone();
        let expanded_message_details = self.expanded_message_details.clone();
        let message_images = self.message_images.clone();
        let expanded_relayed_messages = self.expanded_relayed_messages.clone();
        let expanded_tool_calls = self.expanded_tool_calls.clone();
        let tool_details = self.tool_details.clone();
        let tool_pairs = self.tool_pairs.clone();
        let tool_groups = self.tool_groups.clone();
        let expanded_tool_groups = self.expanded_tool_groups.clone();
        let expanded_thinking = self.expanded_thinking.clone();
        let live_shell = self.live_shell.clone();
        let unloaded_runs = self
            .loaded_runs
            .iter()
            .filter(|loaded| loaded.next_page().is_some())
            .map(|loaded| loaded.metadata.run)
            .collect::<HashSet<_>>();
        // The stretch still growing says what is happening, so no second row repeats it.
        let live_stretch = tool_groups.live(&rows, self.run);
        let growing = live_stretch.filter(|_| provisional_text.is_none());
        let live_step = growing.and_then(|start| {
            if compacting {
                Some((start, COMPACTING_CONTEXT, LoaderMode::Compacting))
            } else if has_reasoning && !retrying {
                Some((start, "Thinking", LoaderMode::Thinking))
            } else {
                activity_visible.then_some((start, "Working", LoaderMode::Working))
            }
        });
        // A running tool row already shows a spinner; the status line repeats it only to say
        // what the tool is doing.
        let activity_visible = activity_visible
            && growing.is_none()
            && !(quiet_tool
                && rows.iter().any(|row| {
                    self.run == Some(row.run)
                        && row.message().is_some_and(|message| {
                            message.content().iter().any(|block| {
                                matches!(block, ContentBlock::ToolCall(call)
                                if !tool_pairs.results.contains_key(&(row.run, call.id())))
                            })
                        })
                }));
        let terminal_notices: HashMap<_, _> = self
            .loaded_runs
            .iter()
            .filter_map(|loaded| {
                if Some(loaded.metadata.run) == self.live_failure {
                    return None;
                }
                // Only the latest failure can be continued, and not once another run has started.
                let continues = loaded.metadata.state == Some(hull_core::RunState::Failed)
                    && loaded
                        .metadata
                        .error
                        .as_deref()
                        .is_some_and(hull_runtime::ProviderError::reason_continues)
                    && loaded.descriptor_index == 0
                    && self.run.is_none_or(|run| run == loaded.metadata.run);
                let notice = match loaded.metadata.state {
                    Some(hull_core::RunState::Failed) => (
                        loaded.metadata.error.as_deref().map_or_else(
                            || "Response failed.".to_owned(),
                            |error| format!("Response failed. {error}"),
                        ),
                        false,
                    ),
                    Some(hull_core::RunState::Interrupted) => {
                        let notice = if loaded.descriptor_index == 0 && self.run.is_none() {
                            "Interrupted. Send a message to continue."
                        } else {
                            "Response interrupted."
                        };
                        (notice.to_owned(), true)
                    }
                    Some(hull_core::RunState::Cancelled) => ("Stopped".to_owned(), true),
                    _ => return None,
                };
                // Once a later run exists, this failure is history.
                let past = loaded.descriptor_index > 0;
                Some((loaded.metadata.run, (notice.0, notice.1, past, continues)))
            })
            .collect();
        let question_answers = self.question_answers.clone();
        let top_inset = self.title_strip_inset();
        let rewind_boundary = self.rewind_boundary();
        let visibility_owner = weak.clone();
        let find_results = self.find.as_ref().map(|find| find.results.clone());
        let selected_row = find_results
            .as_ref()
            .and_then(|results| results.matches.get(results.selected))
            .map(|hit| hit.row);
        let long_markdown = self.long_markdown.views.clone();
        div().flex_1().min_h_0().w_full().flex().flex_col().child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .on_children_prepainted(move |_, _, cx| {
                    // The transcript may close before prepaint.
                    visibility_owner
                        .update(cx, |this, cx| this.update_question_visibility(cx))
                        .ok();
                })
                .child(
                    div().w_full().h_full().child(
                        list(self.list.clone(), move |index, window, cx| {
                            let focus_key = rows
                                .get(index)
                                .map(|row| row.key().suffix())
                                .unwrap_or_default();
                            let (copy_focus, copy_was_focused) = window
                                .use_keyed_state(
                                    format!("transcript-copy-focus-{focus_key}"),
                                    cx,
                                    |_, cx| {
                                        (
                                            cx.focus_handle(),
                                            std::rc::Rc::<std::cell::Cell<bool>>::default(),
                                        )
                                    },
                                )
                                .read(cx)
                                .clone();
                            let render_context = TranscriptRenderContext {
                                cx,
                                weak: &weak,
                                copied_target,
                                list: &list_state,
                                copy_focus: &copy_focus,
                                copy_was_focused: &copy_was_focused,
                                code_scroll_controls: &code_scroll_controls,
                                expanded_message_details: &expanded_message_details,
                                message_images: &message_images,
                                expanded_relayed_messages: &expanded_relayed_messages,
                                expanded_tool_calls: &expanded_tool_calls,
                                tool_details: &tool_details,
                                tool_pairs: &tool_pairs,
                                tool_groups: &tool_groups,
                                expanded_tool_groups: &expanded_tool_groups,
                                expanded_thinking: &expanded_thinking,
                                live_shell: &live_shell,
                                unloaded_runs: &unloaded_runs,
                                rows: &rows,
                                row_index: index,
                                live_step: live_step.map(|(start, label, mode)| {
                                    let step = if retrying {
                                        activity_description.as_deref().unwrap_or(label)
                                    } else {
                                        label
                                    };
                                    (start, step, mode)
                                }),
                                assistant_name: &assistant_name,
                                find: find_results.as_deref(),
                                long_markdown: &long_markdown,
                                window,
                            };
                            let rendered = rows.get(index).map_or_else(
                                || div().into_any(),
                                |row| {
                                    let display_message =
                                        row.message().and_then(transcript_message_for_display);
                                    let message = match (&row.kind, display_message.as_deref()) {
                                        (TranscriptRowKind::TerminalNotice, _) => {
                                            terminal_notices.get(&row.run).map_or_else(
                                                || div().into_any(),
                                                |(notice, interrupted, past, continues)| {
                                                    render_run_notice(
                                                        row.run,
                                                        notice,
                                                        *interrupted,
                                                        *past,
                                                        continues.then(|| weak.clone()),
                                                        render_context.cx,
                                                    )
                                                },
                                            )
                                        }
                                        (_, None) => {
                                            return div().w_full().h(px(0.)).min_h_0().into_any();
                                        }
                                        (
                                            TranscriptRowKind::Prompt {
                                                index,
                                                started_at,
                                                fresh_start,
                                                ..
                                            },
                                            Some(display_message),
                                        ) => {
                                            let prompt = render_message_row(
                                                display_message,
                                                row.key(),
                                                (*index + 1) as u64,
                                                Some(*started_at),
                                                CompactionDivider::First,
                                                &render_context,
                                            );
                                            match fresh_start {
                                                Some(request) => div()
                                                    .w_full()
                                                    .child(render_context_divider(
                                                        context_divider_id(row.key()),
                                                        format!("Started fresh · {request}"),
                                                        render_context.cx,
                                                    ))
                                                    .child(prompt)
                                                    .into_any(),
                                                None => prompt.into_any(),
                                            }
                                        }
                                        (
                                            TranscriptRowKind::Block(block),
                                            Some(display_message),
                                        ) => render_message_row(
                                            display_message,
                                            row.key(),
                                            block.sequence,
                                            block.committed_at,
                                            compaction_divider(&rows, index),
                                            &render_context,
                                        )
                                        .into_any(),
                                    };
                                    let rewound = rewind_boundary.is_some_and(|end| index >= end);
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        // FigCraft leaves a clear band between the header and the first row.
                                        .when(index == 0, |row| {
                                            row.pt(px(crate::theme::spacing::XL
                                                + crate::theme::spacing::XXS
                                                + top_inset))
                                        })
                                        .when(rewind_boundary == Some(index), |row| {
                                            row.child(render_rewind_divider(render_context.cx))
                                        })
                                        .when_some(date_break(&rows, index), |wrapper, label| {
                                            wrapper.child(render_context_divider(
                                                format!("transcript-date-{}", row.key().suffix()),
                                                label,
                                                render_context.cx,
                                            ))
                                        })
                                        .child(
                                            div()
                                                .w_full()
                                                .flex()
                                                .flex_col()
                                                .when(rewound, |row| {
                                                    row.opacity(crate::theme::REWOUND_ROW_OPACITY)
                                                })
                                                .child(message)
                                                .child(super::questions::render_question_answers(
                                                    row,
                                                    &rows,
                                                    &tool_pairs,
                                                    &question_answers,
                                                    render_context.cx,
                                                )),
                                        )
                                        .when(
                                            index + 1 == rows.len()
                                                && rewind_boundary == Some(rows.len()),
                                            |row| {
                                                row.child(render_rewind_divider(render_context.cx))
                                            },
                                        )
                                        .into_any()
                                },
                            );
                            let last = index.checked_add(1) == Some(rows.len());
                            // The list spans the pane so every margin scrolls it; each row keeps the
                            // centred column. The last row rests a fade's height above the viewport edge.
                            let column = |row: gpui::AnyElement| {
                                div()
                                    .w_full()
                                    .flex()
                                    .justify_center()
                                    .when(rail_gutter, |row| {
                                        row.px(px(super::navigator::RAIL_GUTTER))
                                    })
                                    .when(last, |row| row.pb(px(BOTTOM_FADE_HEIGHT)))
                                    // Both Markdown and plain text request a line reveal during prepaint.
                                    // Give that request headroom without moving the list on open.
                                    .when(selected_row == Some(index), |row| {
                                        row.on_children_prepainted(move |_, window, _| {
                                            if let Some(mut bounds) = window.take_autoscroll() {
                                                let clearance =
                                                    px(top_inset + super::find::FIND_CLEARANCE);
                                                bounds.origin.y -= clearance;
                                                bounds.size.height += clearance;
                                                window.request_autoscroll(bounds);
                                            }
                                        })
                                    })
                                    .child(chat_column().child(row))
                                    .into_any()
                            };
                            if last {
                                column(
                                    div()
                                        .w_full()
                                        .child(rendered)
                                        .when(has_reasoning, |row| {
                                            let header = render_thinking_row(
                                                ThinkingRow::Live {
                                                    arriving: thinking,
                                                    stretched: live_stretch.is_some(),
                                                },
                                                None,
                                                reasoning.as_ref().map(TextView::new),
                                                live_thinking,
                                                render_context.weak,
                                                render_context.cx,
                                            );
                                            row.children(render_live_thinking_step(
                                                header,
                                                live_stretch,
                                                &render_context,
                                            ))
                                        })
                                        .when_some(provisional_text.as_ref(), |row, text| {
                                            row.child(render_provisional(
                                                text,
                                                &assistant_name,
                                                render_context.weak,
                                                render_context.cx,
                                            ))
                                        })
                                        .when(activity_visible, |row| {
                                            row.child(render_inline_activity(
                                                activity_mode,
                                                activity_description.clone(),
                                                render_context.cx,
                                            ))
                                        })
                                        .into_any(),
                                )
                            } else {
                                column(rendered)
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
            return;
        }
        let mut code_index = 0;
        for segment in transcript_segments(&message_text(body)) {
            if let TranscriptSegment::Code { text, language } = segment {
                let target = TranscriptCopyTarget::Code {
                    message,
                    index: code_index,
                };
                code_index += 1;
                let block = gpui_kit::base::text::CodeBlock::from_code(text, language);
                if self
                    .code_scroll_controls
                    .get(&target)
                    .is_some_and(|control| control.block == block)
                {
                    continue;
                }
                let code = block.code();
                let large = code.len() > crate::components::MAX_CODE_BLOCK_HIGHLIGHT_BYTES;
                let mut numbers = String::new();
                if !large {
                    for number in 1..=code.split('\n').count() {
                        if number > 1 {
                            numbers.push('\n');
                        }
                        numbers.push_str(&number.to_string());
                    }
                }
                let controls = Rc::make_mut(&mut self.code_scroll_controls);
                if let Some(control) = controls.get_mut(&target) {
                    control.block = block;
                    control.syntax = Default::default();
                    control.line_numbers = numbers.into();
                    control.large = large;
                } else {
                    controls.insert(
                        target,
                        TranscriptCodeScrollControl {
                            scroll: ScrollHandle::new(),
                            focus: cx.focus_handle().tab_stop(true),
                            copy_focus: cx.focus_handle(),
                            copy_was_focused: std::rc::Rc::default(),
                            block,
                            line_numbers: numbers.into(),
                            large,
                            syntax: Default::default(),
                        },
                    );
                }
            }
        }
    }
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_message_images(cx);
        self.sync_long_markdown(cx);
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
        let navigator = self.turn_navigator(window, cx);
        let follow_latest = self.follow_latest_overlay(cx);
        // Over visible messages the status row floats, so it never moves the reading position.
        let toolbar = self.render_toolbar(cx);
        let (toolbar, floating_toolbar) = if self.rows.is_empty() {
            (Some(toolbar), None)
        } else {
            let toolbar = toolbar.absolute().left_0().bg(theme.bg);
            (None, Some(toolbar.top(px(self.title_strip_inset()))))
        };
        div()
            .id("transcript-view")
            .debug_selector(|| "transcript-view".to_owned())
            .size_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .children(toolbar.map(|toolbar| div().pt(px(self.title_strip_inset())).child(toolbar)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(
                        self.render_content(window, cx, &weak, navigator.is_some())
                            .id("transcript-reading-region")
                            .role(gpui::Role::Group)
                            .aria_label("Transcript")
                            .test_support()
                            .track_focus(&self.reading_focus)
                            .tab_stop(false),
                    )
                    .child(scroll_fade(cx))
                    .children(navigator)
                    .children(follow_latest)
                    .children(floating_toolbar)
                    .children(self.render_find(cx)),
            )
            .children(self.render_rewind_confirmation(cx))
    }
}

impl TranscriptView {
    /// The Hull chat has no header bar, so its transcript runs to the window's top edge.
    pub(super) fn title_strip_inset(&self) -> f32 {
        if self.target.project.is_none() {
            TITLEBAR_HEIGHT
        } else {
            0.
        }
    }
}

fn render_inline_activity(
    mode: LoaderMode,
    description: Option<String>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let label = description.as_deref().map_or_else(
        || "Hull is working".to_owned(),
        |text| format!("Hull: {text}"),
    );
    div()
        .id("transcript-inline-activity-status")
        .debug_selector(|| "transcript-inline-activity-status".to_owned())
        .role(gpui::Role::Status)
        .aria_label(label)
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::ICON_GAP))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::XS))
        .text_size(px(crate::theme::META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child(crate::hull_spinner::hull_spinner_for(
            mode,
            crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
            true,
            cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .child(description.unwrap_or_else(|| "Working".into())),
        )
        .test_support()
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
    let thinking = || {
        message.reasoning_summary().map(|summary| {
            let state = render_context.expanded_thinking.state(&key);
            let which = ThinkingRow::Saved(key);
            render_thinking_row(
                which,
                message.path_context(),
                state.map(|_| {
                    TextView::markdown(
                        format!("{}-markdown", which.id()),
                        without_control_and_bidi_keeping_lines(summary),
                    )
                }),
                state,
                render_context.weak,
                render_context.cx,
            )
        })
    };
    if message
        .content()
        .iter()
        .any(|block| matches!(block, ContentBlock::ToolCall(_)))
    {
        render_tool_call_row(
            &message,
            key,
            display_sequence,
            committed_at,
            thinking,
            render_context,
        )
    } else {
        let body = render_plain_message_row(
            &message,
            key,
            display_sequence,
            committed_at,
            compaction_divider,
            render_context,
        );
        // A turn may end on empty text, which gets no author heading of its own.
        let silent = !message.content().iter().any(tool_calls::is_prose);
        match render_thinking_step(thinking, render_context) {
            Some(thinking) => div()
                .w_full()
                .flex()
                .flex_col()
                .child(thinking)
                .when(!silent, |row| row.child(body)),
            None if silent && message.role() == Role::Assistant => div(),
            None => body,
        }
    }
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
        return if compaction_divider == CompactionDivider::Hidden {
            div()
        } else {
            render_context_divider(
                context_divider_id(key),
                compaction_divider_text(
                    committed_at,
                    compaction_divider == CompactionDivider::Again,
                ),
                cx,
            )
        };
    }
    let Some((role, display_text)) = transcript_display_message(message) else {
        return div();
    };
    let sender = sender_display_label(message);
    let is_relayed = sender.is_some();
    let is_human = message.role() == Role::User && sender.is_none();
    let role = sender.as_deref().unwrap_or(role);
    let display_role = if sender.is_none() && message.role() == Role::Assistant {
        render_context.assistant_name
    } else {
        role
    };
    // Seat replies are agent Markdown like the assistant's own text; only typed text stays plain.
    let markdown = message.role() == Role::Assistant || sender.is_some();
    let research_result = research_result_for_message(message);
    let inbox_question = inbox_question_result_for_message(message);
    let mut body = research_result
        .as_ref()
        .map(ResearchTranscript::copy_text)
        .or_else(|| {
            inbox_question
                .as_ref()
                .map(|result| result.summary.to_owned())
        })
        .unwrap_or(display_text);
    if is_relayed && message.display_text().is_none() {
        body = relay_body(&body);
    }
    let copy_body = if inbox_question.is_some() {
        message_text(message)
    } else {
        body.clone()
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
    )
    .opacity(0.)
    .group_hover("transcript-message", |style| style.opacity(1.))
    .focus(|style| style.opacity(1.));
    let row = div()
        .group("transcript-message")
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM));
    if let Some(sender) = sender.as_deref() {
        return row.child(render_relayed_message(
            key,
            message,
            sender,
            &body,
            message_copy,
            render_context,
        ));
    }
    let rendered_message = if let Some(result) = &inbox_question {
        render_inbox_question_details(result, expanded, cx)
    } else {
        research_result.as_ref().map_or_else(
            || render_message_content(key, message, &body, markdown, display_role, render_context),
            // Without its call there is no telling a search from a look-alike.
            |result| render_research_result_details(result, None, expanded, cx),
        )
    };
    // A typed message or an agent reply; relayed seat messages and tool rows are not rewind points.
    let message_id = message.id();
    let rewind = (message.role() == Role::Assistant || is_human).then(|| {
        let is_user = message.role() == Role::User;
        let weak = weak.clone();
        crate::components::quiet_icon_action(
            format!("transcript-message-rewind-{suffix}"),
            IconName::Undo2,
            (
                "Rewind to here",
                format!(
                    "Rewind to this {}",
                    if is_user { "message" } else { "reply" }
                ),
            ),
            cx,
        )
        .opacity(0.)
        .group_hover("transcript-message", |style| style.opacity(1.))
        .focus(|style| style.opacity(1.))
        .on_click(move |_, window, cx| {
            // The view or window may already be closed.
            weak.update(cx, |this, cx| {
                this.ask_rewind(message_id, is_user, window, cx)
            })
            .ok();
        })
    });
    row.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::spacing::XS))
            .when(is_human, |header| header.flex_row_reverse())
            .child(render_message_row_labels(
                // A result shown apart from its call has no name worth showing.
                (
                    (message.role() != Role::Tool).then_some(display_role),
                    is_human,
                ),
                committed_at,
                key,
                expanded,
                research_result.as_ref(),
                inbox_question.as_ref(),
                render_context,
            ))
            .child(
                focus_reveal_region(
                    render_context.list.clone(),
                    render_context.copy_focus,
                    render_context.copy_was_focused,
                )
                .flex()
                .items_center()
                .gap(px(crate::theme::spacing::XS))
                .child(message_copy)
                .children(rewind),
            ),
    )
    .when(!body.is_empty(), |row| {
        row.child(rendered_message.when(is_human, |bubble| {
            bubble
                .debug_selector(move || format!("human-message-{suffix}"))
                .self_end()
                .w_auto()
                .max_w(px(crate::theme::HUMAN_MESSAGE_MAX_WIDTH))
                .px(px(crate::theme::spacing::SM))
                .py(px(crate::theme::spacing::XXS))
                .rounded(px(crate::theme::SURFACE_RADIUS))
                .bg(cx.hull_theme().surface)
        }))
    })
    .children(
        super::images::render_message_images(
            message,
            super::images::ImageRow::Sent,
            render_context.message_images,
            weak,
            cx,
        )
        .map(|images| images.when(is_human, |images| images.self_end().justify_end())),
    )
}

/// Removes only Hull's own leading relay envelope from rows written before display text existed.
/// The message body remains untouched, including another identical-looking line inside the body.
/// The text of each Markdown segment a message row draws, in the order it draws them.
pub(super) fn markdown_sources(message: &Message) -> Vec<String> {
    let relayed = sender_display_label(message).is_some();
    if message.role() != Role::Assistant && !relayed {
        return Vec::new();
    }
    let Some((_, mut body)) = transcript_display_message(message) else {
        return Vec::new();
    };
    if relayed && message.display_text().is_none() {
        body = relay_body(&body);
    }
    let file_names = crate::transcript::links::attached_file_names(message);
    transcript_segments(&body)
        .into_iter()
        .filter_map(|segment| match segment {
            TranscriptSegment::Text(text) if !text.is_empty() => {
                Some(crate::transcript::links::linkify_paths(&text, &file_names).into_owned())
            }
            _ => None,
        })
        .collect()
}

pub(super) fn relay_body(body: &str) -> String {
    body.strip_prefix("Message from ")
        .and_then(|framed| framed.split_once(":\n\n"))
        .map_or_else(|| body.to_owned(), |(_, message)| message.to_owned())
}

fn render_relayed_message(
    key: TranscriptMessageKey,
    message: &Message,
    sender: &str,
    body: &str,
    message_copy: Button,
    render_context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let cx = render_context.cx;
    let theme = cx.hull_theme();
    let suffix = key.suffix();
    let state = render_context.expanded_relayed_messages.state(&key);
    let expanded = state.is_some_and(crate::components::DisclosureState::is_open);
    let is_long = crate::components::needs_message_preview(body);
    let content = render_message_content(key, message, body, true, sender, render_context);
    let body = if is_long {
        crate::components::DisclosureReveal::new(format!("relay-body-{suffix}"), content)
            .preview(px(crate::theme::BODY_LINE_HEIGHT * 3.))
            .state(state.unwrap_or(crate::components::DisclosureState::Closing))
            .into_any_element()
    } else {
        content.into_any_element()
    };
    let toggle_id = format!("transcript-relayed-message-toggle-{suffix}");
    div()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        // The surface reaches past the text edges, so the name, body and chevron sit on them.
        .mx(px(-crate::theme::spacing::SM))
        .px(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::SM))
        .rounded(px(crate::theme::SURFACE_RADIUS))
        .bg(theme.surface)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(crate::theme::spacing::SM))
                .child(
                    // A long path wraps, so the seat at its end always shows.
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(sender.to_owned()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::XS))
                        .child(message_copy)
                        .children(is_long.then(|| {
                            crate::components::message_disclosure(
                                toggle_id,
                                expanded,
                                &format!("from {sender}"),
                                cx,
                            )
                            .on_click({
                                let weak = render_context.weak.clone();
                                move |_, _, cx| {
                                    // The view or window may already be closed.
                                    weak.update(cx, |this, cx| {
                                        this.list.pause_following_tail();
                                        if let Some(index) =
                                            this.rows.iter().position(|row| row.key() == key)
                                        {
                                            this.list.remeasure_items(index..index + 1);
                                        }
                                        let generation = this.expanded_relayed_messages.toggle(key);
                                        this.settle_disclosure(
                                            move |this| {
                                                this.expanded_relayed_messages
                                                    .settle(&key, generation)
                                            },
                                            cx,
                                        );
                                        cx.notify();
                                    })
                                    .ok();
                                }
                            })
                        })),
                ),
        )
        .child(body)
}

fn render_message_row_labels(
    (role, is_user): (Option<&str>, bool),
    committed_at: Option<hull_core::Timestamp>,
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
        .when(is_user, |labels| labels.flex_row_reverse())
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .children(role.map(|role| {
            div()
                .text_size(px(crate::theme::LABEL_SIZE))
                .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
                .font_weight(if is_user {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(if is_user {
                    theme.transcript_user
                } else {
                    theme.transcript_agent
                })
                .child(role.to_owned())
        }))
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
        // Shown while the pointer is over the message or an action on it has keyboard focus.
        .children(committed_at.map(|at| {
            let shown = render_context
                .copy_focus
                .contains_focused(render_context.window, cx);
            div()
                .text_size(px(crate::theme::META_SIZE))
                .text_color(theme.text_muted)
                .opacity(if shown { 1. } else { 0. })
                .group_hover("transcript-message", |style| style.opacity(1.))
                .child(crate::format::message_time(
                    at,
                    hull_core::Timestamp::now(),
                    &jiff::tz::TimeZone::system(),
                ))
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

fn context_divider_id(key: TranscriptMessageKey) -> String {
    format!("transcript-context-divider-{}", key.suffix())
}

/// When the row's message was saved. Hidden rows and run notices have no time of their own.
fn row_time(row: &TranscriptRow) -> Option<hull_core::Timestamp> {
    row.message().and_then(transcript_message_for_display)?;
    match &row.kind {
        TranscriptRowKind::Prompt { started_at, .. } => Some(*started_at),
        TranscriptRowKind::Block(block) => block.committed_at,
        TranscriptRowKind::TerminalNotice => None,
    }
}

/// The date break above a row: where the day changes, and above the first row of an earlier day.
fn date_break(rows: &[TranscriptRow], index: usize) -> Option<String> {
    let timezone = jiff::tz::TimeZone::system();
    let day = |at: hull_core::Timestamp| at.as_utc().to_zoned_datetime(timezone.clone()).date();
    let at = row_time(rows.get(index)?)?;
    let now = hull_core::Timestamp::now();
    let previous = rows[..index].iter().rev().find_map(row_time).unwrap_or(now);
    (day(at) != day(previous)).then(|| crate::format::day_label(at, now, &timezone))
}

fn render_context_divider(id: String, label: String, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div().w_full().child(
        div()
            .id(id)
            .role(gpui::Role::Label)
            .aria_label(label.clone())
            .test_support()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::spacing::LG))
            .py(px(crate::theme::spacing::XS))
            .child(div().flex_1().border_t_1().border_color(theme.border))
            .child(
                div()
                    .text_size(px(crate::theme::META_SIZE))
                    .text_color(theme.text_muted)
                    .child(label),
            )
            .child(div().flex_1().border_t_1().border_color(theme.border)),
    )
}

/// Where the conversation will end if the pending rewind is confirmed.
fn render_rewind_divider(cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div().w_full().child(
        div()
            .id("transcript-rewind-divider")
            .role(gpui::Role::Label)
            .aria_label("Conversation will end here")
            .test_support()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::spacing::MD))
            .py(px(crate::theme::spacing::XS))
            .child(
                div()
                    .flex_1()
                    .border_t_1()
                    .border_color(theme.border_strong),
            )
            .child(
                div()
                    .text_size(px(crate::theme::META_SIZE))
                    .text_color(theme.accent)
                    .child("Conversation will end here"),
            )
            .child(
                div()
                    .flex_1()
                    .border_t_1()
                    .border_color(theme.border_strong),
            ),
    )
}

pub(super) struct ToolFileCardDetails {
    pub(super) title: String,
    pub(super) preview: Option<String>,
}

/// The seat that sent a relayed message, so it is not shown as "You". The label is display text
/// only: control and bidi characters dropped and the length bounded, with room for a whole
/// `Project / Pod / Seat` path.
pub(super) fn sender_display_label(message: &Message) -> Option<String> {
    let label = without_control_and_bidi(message.sender_label()?);
    let label = bounded_text(label.trim(), 200);
    (!label.is_empty()).then_some(label)
}

/// Like [`crate::format::without_control_and_bidi`] for multi-line message bodies: line breaks and tabs stay so
/// Markdown still parses.
pub(super) fn without_control_and_bidi_keeping_lines(text: &str) -> String {
    text.chars()
        .filter(|&c| matches!(c, '\n' | '\t') || !is_control_or_bidi(c))
        .collect()
}

pub(super) fn transcript_display_message(message: &Message) -> Option<(&'static str, String)> {
    if message.covered_up_to().is_some() {
        return None;
    }
    if let Some(display) = message.display_text() {
        return Some((
            role_label(message.role()),
            without_control_and_bidi_keeping_lines(display),
        ));
    }
    let text = message_text(message);
    if let Some(summary) = failed_hook_summary(message) {
        return Some(("Hook", summary.to_owned()));
    }
    if message.role() == Role::Tool
        && let Some(summary) = file_tool_result_summary(&text)
    {
        return Some(("Tool", summary));
    }
    Some((role_label(message.role()), text))
}

/// What a tool result says when a hook, not the tool, failed.
pub(super) fn failed_hook_summary(message: &Message) -> Option<&'static str> {
    let [ContentBlock::ToolResult(result)] = message.content() else {
        return None;
    };
    match result.outcome() {
        hull_core::ToolOutcome::Error { code, message } => {
            pre_tool_use_error_summary(code, message)
        }
        _ => None,
    }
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

pub(super) fn message_text(message: &Message) -> String {
    let mut parts = Vec::new();
    append_content(&mut parts, message.content());
    let text = if parts.is_empty() && super::images::message_images(message).next().is_none() {
        "No text content".to_owned()
    } else {
        parts.join("\n")
    };
    if message.role() == Role::Tool {
        let urls_redacted = redact_embedded_urls(&text);
        credential_redaction::redact_tool_text(&urls_redacted)
    } else {
        text
    }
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
            // Shown as the image itself.
            ContentBlock::Image { .. } => {}
            ContentBlock::File { name, .. } => parts.push(without_control_and_bidi(name)),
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

/// How a failed, interrupted or stopped run ends in the transcript.
fn render_run_notice(
    run: RunId,
    notice: &str,
    interrupted: bool,
    past: bool,
    continues: Option<gpui::WeakEntity<TranscriptView>>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let text = div()
        .id(format!("run-failure-{run}"))
        .role(gpui::Role::Status)
        .aria_label(notice.to_owned())
        .px(px(crate::theme::spacing::MD))
        .when(interrupted, |notice| {
            notice
                .h(px(crate::theme::CONTROL_HEIGHT))
                .flex()
                .items_center()
                .text_color(theme.text_muted)
        })
        .when(!interrupted, |notice| {
            notice.text_color(if past {
                theme.text_muted
            } else {
                theme.status_error
            })
        })
        .text_size(px(crate::theme::META_SIZE))
        .child(notice.to_owned())
        .test_support();
    let Some(view) = continues else {
        return text.into_any_element();
    };
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(crate::theme::spacing::XS))
        .child(text)
        .child(
            div().px(px(crate::theme::spacing::MD)).child(
                crate::components::action_button(
                    "continue-failed-run",
                    crate::components::ActionVariant::Default,
                    crate::components::ActionSize::Default,
                )
                .label("Continue")
                .on_click(move |_, _, cx| {
                    // The transcript may close while its row is still on screen.
                    view.update(cx, |view, cx| {
                        cx.emit(TranscriptEvent::ContinueRequested {
                            target: view.target,
                        });
                    })
                    .ok();
                }),
            ),
        )
        .into_any_element()
}
