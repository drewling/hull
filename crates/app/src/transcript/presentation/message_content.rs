use super::{
    Disclosures, Role, RunId, SyntaxHighlights, ToolCallId, TranscriptCodeScrollControl,
    TranscriptCopyTarget, TranscriptMessageKey, TranscriptToolPairs, TranscriptView, Window, div,
    point, px,
};
use crate::theme::ActiveHullTheme as _;
use gpui::ScrollHandle;
use gpui::prelude::*;
use gpui_component::ActiveTheme as _;
use gpui_kit::TestSupportExt;
use std::collections::{HashMap, HashSet};

const CODE_LINE_HEIGHT: f32 = 20.0;

gpui::actions!(
    hull_code_view,
    [ScrollLeft, ScrollRight, ScrollStart, ScrollEnd]
);

enum CodeScroll {
    Left,
    Right,
    Start,
    End,
}

pub(crate) fn code_scroll_bindings() -> [gpui::KeyBinding; 4] {
    [
        gpui::KeyBinding::new("left", ScrollLeft, Some("TranscriptCode")),
        gpui::KeyBinding::new("right", ScrollRight, Some("TranscriptCode")),
        gpui::KeyBinding::new("home", ScrollStart, Some("TranscriptCode")),
        gpui::KeyBinding::new("end", ScrollEnd, Some("TranscriptCode")),
    ]
}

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

pub(crate) fn opening_fence(line: &str) -> Option<(u8, usize, Option<String>)> {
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

pub(crate) fn closing_fence(line: &str, marker: u8, opening_length: usize) -> bool {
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
    pub(super) list: &'a gpui::ListState,
    pub(super) copy_focus: &'a gpui::FocusHandle,
    pub(super) copy_was_focused: &'a std::rc::Rc<std::cell::Cell<bool>>,
    pub(super) code_scroll_controls: &'a HashMap<TranscriptCopyTarget, TranscriptCodeScrollControl>,
    pub(super) expanded_message_details: &'a HashSet<TranscriptMessageKey>,
    pub(super) message_images:
        &'a HashMap<gpui::SharedString, crate::transcript::images::Thumbnail>,
    pub(super) expanded_relayed_messages: &'a Disclosures<TranscriptMessageKey>,
    pub(super) expanded_tool_calls: &'a Disclosures<(TranscriptMessageKey, ToolCallId)>,
    pub(super) tool_details: &'a super::super::ToolDetails,
    pub(super) tool_pairs: &'a TranscriptToolPairs,
    pub(super) tool_groups: &'a super::tool_calls::ToolGroups,
    pub(super) expanded_tool_groups: &'a Disclosures<TranscriptMessageKey>,
    pub(super) expanded_thinking: &'a Disclosures<TranscriptMessageKey>,
    pub(super) live_shell: &'a HashMap<ToolCallId, hull_runtime::LiveShellOutput>,
    pub(super) unloaded_runs: &'a HashSet<RunId>,
    pub(super) rows: &'a [super::TranscriptRow],
    pub(super) row_index: usize,
    /// The stretch a live run is adding to, and what it is doing between calls.
    pub(super) live_step: Option<(usize, &'a str, crate::hull_spinner::LoaderMode)>,
    pub(super) assistant_name: &'a str,
    pub(super) window: &'a Window,
    pub(super) find: Option<&'a super::super::find::FindResults>,
    pub(super) long_markdown: &'a HashMap<
        (TranscriptMessageKey, usize),
        gpui::Entity<gpui_kit::base::text::TextViewState>,
    >,
}

pub(super) fn render_message_content(
    key: TranscriptMessageKey,
    message: &hull_core::Message,
    body: &str,
    markdown: bool,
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
    let file_names = crate::transcript::links::attached_file_names(message);
    for (segment_index, segment) in transcript_segments(body).into_iter().enumerate() {
        match segment {
            TranscriptSegment::Text(text) if !text.is_empty() && markdown => {
                let rendered = if let Some(rich) = context
                    .find
                    .and_then(|find| find.parsed_rich(key, segment_index, context.cx))
                {
                    gpui_kit::base::text::TextView::new(rich)
                } else if let Some(long) = context.long_markdown.get(&(key, text_index)) {
                    gpui_kit::base::text::TextView::new(long)
                } else {
                    gpui_kit::base::text::TextView::markdown(
                        format!("transcript-markdown-{key_suffix}-{text_index}"),
                        crate::transcript::links::linkify_paths(&text, &file_names).into_owned(),
                    )
                };
                message_content = message_content.child(div().w_full().child(assistant_text(
                    rendered,
                    context.weak,
                    Some(message),
                    context.cx,
                )));
                text_index += 1;
            }
            TranscriptSegment::Text(text) if !text.is_empty() => {
                // Plain text stays verbatim; only file mentions become links.
                let links = crate::transcript::links::path_ranges(&text, &file_names);
                let paths: Vec<String> = links
                    .iter()
                    .map(|range| text[range.clone()].to_owned())
                    .collect();
                let link_style = gpui::HighlightStyle {
                    color: Some(context.cx.hull_theme().accent.into()),
                    ..Default::default()
                };
                let found = context
                    .find
                    .map_or_default(|find| find.ranges((key, segment_index), context.cx));
                // A find match wins over link colour where they overlap; the link still clicks.
                let mut highlights: Vec<_> = links
                    .iter()
                    .filter(|link| {
                        !found
                            .iter()
                            .any(|(hit, _)| hit.start < link.end && link.start < hit.end)
                    })
                    .map(|range| (range.clone(), link_style))
                    .collect();
                highlights.extend(found);
                highlights.sort_by_key(|(range, _)| range.start);
                let weak = context.weak.clone();
                let path_context = message.path_context().cloned();
                let styled = gpui::StyledText::new(text).with_highlights(highlights);
                let layout = styled.layout().clone();
                let rendered = gpui::InteractiveText::new(
                    gpui::ElementId::Name(
                        format!("transcript-text-{key_suffix}-{segment_index}").into(),
                    ),
                    styled,
                )
                .on_click(links, move |index, window, cx| {
                    crate::transcript::links::open_link(
                        &weak,
                        &paths[index],
                        path_context.as_ref(),
                        false,
                        window,
                        cx,
                    );
                });
                message_content = message_content.child(
                    div()
                        .w_full()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .text_color(context.cx.hull_theme().text)
                        .child(crate::transcript::find::reveal_line(
                            rendered,
                            layout,
                            context
                                .find
                                .and_then(|find| find.take_line(key, segment_index)),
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

fn render_code_block(
    key: TranscriptMessageKey,
    code_index: usize,
    code: (String, Option<String>),
    role: &str,
    context: &TranscriptRenderContext<'_>,
) -> gpui::Div {
    let (code, language) = code;
    let language = language.unwrap_or_else(|| "Code".to_owned());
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
        {
            let weak = context.weak.clone();
            move |_, cx| {
                // The view or window may already be closed.
                weak.update(cx, |this, cx| this.show_copied(target, cx))
                    .ok();
            }
        },
        context.cx,
    );
    let scroll = context.code_scroll_controls.get(&target);
    let copy_wrapper = if let Some(control) = scroll {
        crate::components::focus_reveal_region(
            context.list.clone(),
            &control.copy_focus,
            &control.copy_was_focused,
        )
    } else {
        div()
    };
    let copy_action = copy_wrapper.child(copy_action);
    let large = code.len() > crate::components::MAX_CODE_BLOCK_HIGHLIGHT_BYTES;
    let code_view = render_code_viewport(key, code_index, role, code, scroll, context);

    div()
        .mx(px(crate::theme::spacing::XS))
        .min_w_0()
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
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::spacing::SM))
                        .child(
                            div()
                                .id(format!("transcript-code-language-{suffix}-{code_index}"))
                                .role(gpui::Role::Label)
                                .aria_label(language.clone())
                                .text_size(px(crate::theme::META_SIZE))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(context.cx.hull_theme().text_muted)
                                .child(language)
                                .test_support(),
                        )
                        .when(large, |header| {
                            header.child(
                                div()
                                    .id(format!("transcript-code-large-{suffix}-{code_index}"))
                                    .role(gpui::Role::Label)
                                    .aria_label("Large block shown as plain text")
                                    .text_size(px(crate::theme::META_SIZE))
                                    .text_color(context.cx.hull_theme().text_muted)
                                    .child("Large block shown as plain text")
                                    .test_support(),
                            )
                        }),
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
    let syntax = control
        .filter(|control| !control.large)
        .map(|control| syntax_highlights(control, context))
        .unwrap_or_default();
    let matches = context
        .find
        .map_or_default(|find| find.code_ranges(key, code_index, context.cx));
    let highlights = if matches.is_empty() {
        syntax
    } else {
        gpui::combine_highlights(syntax, matches).collect()
    };
    let code = gpui::StyledText::new(code).with_highlights(highlights);
    let layout = code.layout().clone();
    let code = crate::transcript::find::reveal_line(
        code,
        layout,
        context
            .find
            .and_then(|find| find.take_code_line(key, code_index)),
    );
    let viewport = div()
        .id(format!("transcript-code-scroll-{suffix}-{code_index}"))
        .min_w_0()
        .flex_1()
        .flex()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .whitespace_nowrap()
        .px(px(crate::theme::spacing::SM))
        .py(px(crate::theme::spacing::XXS))
        .text_size(px(crate::theme::BODY_SIZE))
        .line_height(px(CODE_LINE_HEIGHT))
        .font_family(context.cx.theme().mono_font_family.clone())
        .text_color(context.cx.hull_theme().text);
    let viewport = if let Some(control) = control {
        let focus = &control.focus;
        let border_color = if focus.is_focused(context.window) {
            context.cx.hull_theme().focus
        } else {
            gpui::rgba(0)
        };
        let left = control.scroll.clone();
        let right = control.scroll.clone();
        let start = control.scroll.clone();
        let end = control.scroll.clone();
        viewport
            .key_context("TranscriptCode")
            .track_scroll(&control.scroll)
            .track_focus(focus)
            .tab_stop(true)
            .role(gpui::Role::Group)
            .aria_label(code_region_accessibility_label(role, code_index))
            .aria_description("Use Left and Right Arrow keys to scroll this code block.")
            .test_support()
            .border_1()
            .border_color(border_color)
            .on_action(move |_: &ScrollLeft, window, cx| {
                scroll_code_viewport(&left, CodeScroll::Left, window, cx);
            })
            .on_action(move |_: &ScrollRight, window, cx| {
                scroll_code_viewport(&right, CodeScroll::Right, window, cx);
            })
            .on_action(move |_: &ScrollStart, window, cx| {
                scroll_code_viewport(&start, CodeScroll::Start, window, cx);
            })
            .on_action(move |_: &ScrollEnd, window, cx| {
                scroll_code_viewport(&end, CodeScroll::End, window, cx);
            })
            .child(div().flex_shrink_0().child(code))
            .into_any_element()
    } else {
        viewport
            .child(div().flex_shrink_0().child(code))
            .into_any_element()
    };
    div()
        .w_full()
        .flex()
        .items_start()
        .children(control.filter(|control| !control.large).map(|control| {
            div()
                .flex_shrink_0()
                .min_w(px(crate::theme::spacing::XL))
                .px(px(crate::theme::spacing::XXS))
                .py(px(crate::theme::spacing::XXS))
                .border_1()
                .border_color(gpui::rgba(0))
                .text_size(px(crate::theme::META_SIZE))
                .line_height(px(CODE_LINE_HEIGHT))
                .text_color(context.cx.hull_theme().text_faint)
                .child(control.line_numbers.clone())
        }))
        .child(viewport)
}

fn scroll_code_viewport(
    scroll: &ScrollHandle,
    direction: CodeScroll,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let max_offset = scroll.max_offset().x;
    if max_offset <= px(0.) {
        cx.propagate();
        return;
    }
    let current = scroll.offset();
    let next_x = next_code_scroll_offset(
        direction,
        current.x,
        max_offset,
        px(crate::theme::BODY_SIZE * 4.),
    );
    scroll.set_offset(point(next_x, current.y));
    window.prevent_default();
    cx.stop_propagation();
}

fn next_code_scroll_offset(
    direction: CodeScroll,
    current: gpui::Pixels,
    max_offset: gpui::Pixels,
    step: gpui::Pixels,
) -> gpui::Pixels {
    let leftmost = -max_offset;
    match direction {
        CodeScroll::Left => {
            let next = current + step;
            if next > px(0.) { px(0.) } else { next }
        }
        CodeScroll::Right => {
            let next = current - step;
            if next < leftmost { leftmost } else { next }
        }
        CodeScroll::Start => px(0.),
        CodeScroll::End => leftmost,
    }
}

pub(super) fn message_copy_accessibility_label(role: &str, sequence: u64) -> String {
    format!("Copy message {sequence} from {role}")
}

fn code_copy_accessibility_label(role: &str, code_index: usize) -> String {
    format!("Copy code block {} from {role}", code_index + 1)
}

/// Assistant prose as Markdown, the same while it streams and once it lands.
fn assistant_text(
    view: gpui_kit::base::text::TextView,
    weak: &gpui::WeakEntity<TranscriptView>,
    message: Option<&hull_core::Message>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let weak = weak.clone();
    let path_context = message.and_then(|message| message.path_context().cloned());
    let live = message.is_none();
    view.image_source(crate::transcript::images::markdown_image(
        weak.clone(),
        message.cloned(),
    ))
    .image_element(crate::transcript::images::markdown_thumbnail(
        weak.clone(),
        message.cloned(),
    ))
    .on_link_click(move |url, _, window, cx| {
        let context = path_context.as_ref();
        crate::transcript::links::open_link(&weak, url, context, live, window, cx);
    })
    .selectable(true)
    .text_size(px(crate::theme::BODY_SIZE))
    .text_color(cx.hull_theme().text)
    .into_any_element()
}

pub(super) fn render_provisional(
    text: &gpui::Entity<gpui_kit::base::text::TextViewState>,
    sender: &str,
    weak: &gpui::WeakEntity<TranscriptView>,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let label = format!("{sender} responding");
    let status = format!("{sender} · responding");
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
                .text_size(px(crate::theme::LABEL_SIZE))
                .line_height(px(crate::theme::LABEL_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.transcript_agent)
                .child(status),
        )
        .child(div().w_full().child(assistant_text(
            gpui_kit::base::text::TextView::new(text),
            weak,
            None,
            cx,
        )))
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

/// Colouring even a short block can take longer than a frame, so code shows plain until a
/// background pass finishes.
fn syntax_highlights(
    control: &TranscriptCodeScrollControl,
    context: &TranscriptRenderContext<'_>,
) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
    let theme = &context.cx.theme().highlight_theme;
    let mut cache = control.syntax.borrow_mut();
    if let Some(cached) = cache
        .as_ref()
        .filter(|cached| std::sync::Arc::ptr_eq(&cached.theme, theme))
    {
        return cached.styles.clone();
    }
    let Some(language) = control.block.lang() else {
        return Vec::new();
    };
    let code = control.block.code();
    let background = context.cx.background_executor().spawn({
        let theme = theme.clone();
        async move { highlight_code(&language, &code, &theme) }
    });
    let slot = std::rc::Rc::downgrade(&control.syntax);
    let weak = context.weak.clone();
    let task = context.cx.spawn(async move |cx| {
        let styles = background.await;
        let Some(slot) = slot.upgrade() else { return };
        if let Some(cached) = slot.borrow_mut().as_mut() {
            cached.styles = styles;
        }
        // The view or window may already be closed.
        weak.update(cx, |_, cx| cx.notify()).ok();
    });
    // A theme change keeps the old colours until the new ones are ready.
    let styles = cache.take().map(|cached| cached.styles).unwrap_or_default();
    *cache = Some(SyntaxHighlights {
        theme: theme.clone(),
        styles: styles.clone(),
        _task: Some(task),
    });
    styles
}

fn highlight_code(
    language: &str,
    code: &str,
    theme: &gpui_component::highlighter::HighlightTheme,
) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
    let mut highlighter = gpui_component::highlighter::SyntaxHighlighter::new(language);
    highlighter.update(None, &gpui_component::Rope::from_str(code), None);
    highlighter.styles(&(0..code.len()), theme)
}
