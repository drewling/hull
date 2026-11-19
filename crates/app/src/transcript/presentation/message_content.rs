use super::CodeBlock;
use super::code_syntax;
use super::{
    Role, ToolCallId, TranscriptCodeScrollControl, TranscriptCopyTarget, TranscriptMessageKey,
    TranscriptToolPairs, TranscriptView, Window, div, point, px,
};
use crate::theme::ActiveHullTheme as _;
use gpui::ScrollHandle;
use gpui::prelude::*;
use gpui_kit::TestSupportExt;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Eq, PartialEq)]
pub(in crate::transcript) enum TranscriptSegment {
    Text(String),
    Code {
        text: String,
        language: Option<String>,
    },
}

pub(in crate::transcript) fn transcript_segments(text: &str) -> Vec<TranscriptSegment> {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut segments = Vec::new();
    let mut plain_text = String::new();
    let mut index = 0;

    while index < lines.len() {
        let Some((marker, fence_length, language)) = opening_fence(lines[index]) else {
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
        segments.push(TranscriptSegment::Code {
            text: code,
            language,
        });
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

fn opening_fence(line: &str) -> Option<(u8, usize, Option<String>)> {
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
    let language = remainder
        .get(fence_length..)?
        .split_whitespace()
        .next()
        .filter(|word| {
            word.chars().all(|character| {
                character.is_ascii_alphanumeric()
                    || matches!(character, '+' | '-' | '_' | '.' | '#')
            })
        })
        .map(str::to_owned);
    Some((marker, fence_length, language))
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

pub(super) struct TranscriptRenderContext<'a> {
    pub(super) cx: &'a gpui::App,
    pub(super) weak: &'a gpui::WeakEntity<TranscriptView>,
    pub(super) copied_target: Option<TranscriptCopyTarget>,
    pub(super) code_scroll_controls: &'a HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    pub(super) expanded_message_details: &'a HashSet<TranscriptMessageKey>,
    pub(super) expanded_tool_calls: &'a HashSet<(TranscriptMessageKey, ToolCallId)>,
    pub(super) tool_pairs: &'a TranscriptToolPairs,
    pub(super) hull_chat: bool,
    pub(super) window: &'a Window,
    pub(super) find: Option<&'a super::super::find::FindResults>,
    pub(super) code_highlights: &'a super::CodeHighlights,
    pub(super) code_bounds: &'a super::CodeBounds,
}

pub(super) fn render_message_content(
    key: TranscriptMessageKey,
    body: &str,
    role: &str,
    display_role: &str,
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
    for (segment_index, segment) in transcript_segments(body).into_iter().enumerate() {
        match segment {
            TranscriptSegment::Text(text) if !text.is_empty() && role == "Assistant" => {
                let rendered = if let Some(rich) =
                    context.find.and_then(|find| find.rich(key, segment_index))
                {
                    gpui_component::text::TextView::new(rich)
                        .style(
                            gpui_component::text::TextViewStyle::default()
                                .paragraph_gap(gpui::rems(0.5)),
                        )
                        .selectable(true)
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(context.cx.hull_theme().text)
                        .into_any_element()
                } else {
                    crate::components::markdown_text(
                        format!("transcript-markdown-{key_suffix}-{text_index}"),
                        text,
                        false,
                        context.cx,
                    )
                    .into_any_element()
                };
                message_content = message_content.child(div().w_full().child(rendered));
                text_index += 1;
            }
            TranscriptSegment::Text(text) if !text.is_empty() => {
                message_content = message_content.child(
                    div()
                        .w_full()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(context.cx.hull_theme().text)
                        .child(gpui::StyledText::new(text).with_highlights(
                            context.find.map_or_else(Vec::new, |find| {
                                find.ranges((key, segment_index), context.cx)
                            }),
                        )),
                );
            }
            TranscriptSegment::Text(_) => {}
            TranscriptSegment::Code { text, language } => {
                message_content = message_content.child(render_code_block(
                    key,
                    code_index,
                    (text, language),
                    display_role,
                    context,
                ));
                code_index += 1;
            }
        }
    }
    message_content
}

/// The copy button in a code block's header. It names the block by its transcript position.
fn render_code_copy(
    key: TranscriptMessageKey,
    code_index: usize,
    role: &str,
    code: String,
    context: &TranscriptRenderContext<'_>,
) -> impl IntoElement {
    let target = TranscriptCopyTarget::Code {
        message: key,
        index: code_index,
    };
    let copied = context.copied_target == Some(target);
    let id = format!("transcript-code-copy-{}-{code_index}", key.suffix());
    crate::components::copy_button(
        id,
        code_copy_accessibility_label(role, code_index),
        code,
        copied,
        {
            let weak = context.weak.clone();
            move |_, cx| {
                // The view or window may already be closed.
                weak.update(cx, |this, cx| this.show_copied(target, cx))
                    .ok();
            }
        },
        context.cx,
    )
}

fn render_code_block(
    key: TranscriptMessageKey,
    code_index: usize,
    code: (String, Option<String>),
    role: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let (code, language) = code;
    let label = language.clone().unwrap_or_else(|| "Code".to_owned());
    let suffix = key.suffix();
    let target = TranscriptCopyTarget::Code {
        message: key,
        index: code_index,
    };
    let grammar = code_syntax::grammar_name(language.as_deref().unwrap_or_default());
    let palette = code_syntax::SyntaxPalette::from_theme(&context.cx.hull_theme()).identity();
    let block = CodeBlock::new((key, code_index), code, grammar.unwrap_or(""), palette);
    // Only a block that could be highlighted is recorded; the rest never enter admission.
    let admissible = grammar.is_some() && block.code.len() <= code_syntax::MAX_HIGHLIGHT_BYTES;
    let recorded = admissible.then(|| block.clone());
    let copy_action = render_code_copy(key, code_index, role, block.code.clone(), context);
    let scroll = context.code_scroll_controls.get(&target);
    let code_view = render_code_viewport(block, role, scroll, context);
    let bounds_recorder = context.code_bounds.clone();
    let recorder = recorded.map(|block| {
        gpui::canvas(
            move |bounds, _, _| bounds_recorder.borrow_mut().push((block, bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    });

    div()
        .relative()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .rounded(px(crate::theme::CONTROL_RADIUS))
        // `surface`, not `raised`: raised equals the page in light mode and hid the card.
        .bg(context.cx.hull_theme().surface)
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
                        .id(format!("transcript-code-language-{suffix}-{code_index}"))
                        .role(gpui::Role::Label)
                        .aria_label(label.clone())
                        .text_size(px(crate::theme::META_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(context.cx.hull_theme().text_muted)
                        .child(label)
                        .test_support(),
                )
                .child(copy_action),
        )
        .when_some(recorder, |card, recorder| card.child(recorder))
        .child(code_view)
}

fn code_region_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Code block {} from {role}", code_index + 1)
}

/// The line-number gutter (omitted above the byte cap) beside the highlighted code text.
fn code_body(code: String, highlights: code_syntax::Spans, gutter_colour: gpui::Rgba) -> gpui::Div {
    let numbers = code_syntax::gutter_numbers(&code);
    let text = gpui::StyledText::new(code).with_highlights(highlights);
    div()
        .flex()
        .items_start()
        .when_some(numbers, |body, numbers| {
            body.child(
                div()
                    .flex_none()
                    .pr(px(crate::theme::spacing::SM))
                    .text_color(gutter_colour)
                    .child(gpui::StyledText::new(numbers)),
            )
        })
        .child(text)
}

fn render_code_viewport(
    block: CodeBlock,
    role: &str,
    control: Option<&TranscriptCodeScrollControl>,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let (key, code_index) = block.key;
    let suffix = key.suffix();
    let theme = context.cx.hull_theme();
    // Plain text until the background job for this exact block has finished; render never parses.
    let no_syntax = Vec::new();
    let syntax = context
        .code_highlights
        .spans_for(block.key, &block.code, block.grammar, &block.palette)
        .unwrap_or(&no_syntax);
    let search = context.find.map_or_else(Vec::new, |find| {
        find.code_ranges(key, code_index, context.cx)
    });
    let highlights = code_syntax::merge_spans(syntax, &search);
    // An oversized block shows no gutter, so its render cost stays with the body text.
    let body = code_body(block.code, highlights, theme.text_faint);
    let viewport = div()
        .id(format!("transcript-code-scroll-{suffix}-{code_index}"))
        .w_full()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .whitespace_nowrap()
        .px(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::XXS))
        .text_size(px(crate::theme::BODY_SIZE))
        .font_family("monospace")
        .text_color(context.cx.hull_theme().text);
    let viewport = if let Some(control) = control {
        let focus = &control.focus;
        let border_color = if focus.is_focused(context.window) {
            context.cx.hull_theme().focus
        } else {
            context.cx.hull_theme().border
        };
        let scroll_handle = control.scroll.clone();
        viewport
            .track_scroll(&control.scroll)
            .track_focus(focus)
            .tab_stop(true)
            .role(gpui::Role::Group)
            .aria_label(code_region_accessibility_label(role, code_index))
            .aria_description("Use Left and Right Arrow keys to scroll this code block.")
            .test_support()
            .border_1()
            .border_color(border_color)
            .on_key_down(move |event, window, cx| {
                scroll_code_viewport(event, &scroll_handle, window, cx);
            })
            .child(body)
            .into_any_element()
    } else {
        viewport.child(body).into_any_element()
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

pub(super) fn message_copy_accessibility_label(role: &str, sequence: u64) -> String {
    format!("Copy message {sequence} from {role}")
}

fn code_copy_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Copy code block {} from {role}", code_index + 1)
}

pub(super) fn render_provisional(text: &str, hull_chat: bool, cx: &gpui::App) -> impl IntoElement {
    let theme = cx.hull_theme();
    let (label, status) = if hull_chat {
        ("Hull responding", "Hull · responding")
    } else {
        ("Assistant responding", "Assistant · responding")
    };
    div()
        .id("transcript-provisional")
        .role(gpui::Role::Status)
        .aria_label(label)
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::XS))
        .px(px(crate::theme::spacing::MD))
        .py(px(crate::theme::spacing::SM))
        .child(
            div()
                .text_size(px(crate::theme::META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(status),
        )
        .child(
            div()
                .w_full()
                .text_size(px(crate::theme::BODY_SIZE))
                .text_color(theme.text)
                .child(text.to_owned()),
        )
        .test_support()
}

pub(super) fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "System",
        Role::HookNote => "Hook",
        Role::User => "You",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
    }
}
