use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use gpui::{
    Context, Entity, FocusHandle, Focusable, HighlightStyle, Subscription, Window, prelude::*,
};
use gpui_component::{
    Disableable, IconName,
    input::{Input, InputEvent, InputState},
    text::{RangeHighlight, TextViewState},
};

use super::{TranscriptMessageKey, TranscriptView, presentation};
use crate::theme::ActiveHullTheme as _;

type SegmentKey = (TranscriptMessageKey, usize);

pub(super) struct FindState {
    input: Entity<InputState>,
    _input_subscription: Subscription,
    _text_subscriptions: Vec<Subscription>,
    previous_focus: Option<FocusHandle>,
    pub(super) results: FindResults,
}

#[derive(Clone, Default)]
pub(super) struct FindResults {
    segments: HashMap<SegmentKey, FindSegment>,
    matches: Vec<FindMatch>,
    selected: usize,
    pending_query_reveal: HashSet<gpui::EntityId>,
}

#[derive(Clone)]
struct FindSegment {
    row: usize,
    text: String,
    code: Option<usize>,
    rich: Option<Entity<TextViewState>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FindMatch {
    row: usize,
    segment: SegmentKey,
    range: Range<usize>,
}

impl TranscriptView {
    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let previous_focus = window.focused(cx);
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("Find in loaded messages"));
            let subscription = cx.subscribe(&input, |this, _, event, cx| match event {
                InputEvent::Change => this.refresh_find_matches(true, false, None, cx),
                InputEvent::PressEnter { shift, .. } => this.move_find_match(*shift, cx),
                _ => {}
            });
            self.find = Some(FindState {
                input,
                _input_subscription: subscription,
                _text_subscriptions: Vec::new(),
                previous_focus,
                results: FindResults::default(),
            });
            self.rebuild_find(cx);
        }
        if let Some(find) = &self.find {
            find.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(find) = self.find.take() else {
            return false;
        };
        if let Some(focus) = find.previous_focus {
            focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn rebuild_find(&mut self, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return;
        }
        let mut segments = HashMap::new();
        let mut subscriptions = Vec::new();
        for (row_index, row) in self.rows.iter().enumerate() {
            let message = row.message();
            if !matches!(
                message.role(),
                hull_core::Role::User | hull_core::Role::Assistant
            ) || message
                .content()
                .iter()
                .any(|block| matches!(block, hull_core::ContentBlock::ToolCall(_)))
            {
                continue;
            }
            let Some((role, body)) = presentation::transcript_display_message(message) else {
                continue;
            };
            let key = row.key();
            let mut code_index = 0;
            for (index, segment) in presentation::transcript_segments(&body)
                .into_iter()
                .enumerate()
            {
                let (text, markdown, code) = match segment {
                    presentation::TranscriptSegment::Text(text) => {
                        (text, role == "Assistant", None)
                    }
                    presentation::TranscriptSegment::Code { text, .. } => {
                        let index = code_index;
                        code_index += 1;
                        (text, false, Some(index))
                    }
                };
                let rich = markdown.then(|| cx.new(|cx| TextViewState::markdown(&text, cx)));
                if let Some(rich) = &rich {
                    subscriptions.push(cx.observe(rich, |this, rich, cx| {
                        this.refresh_find_matches(false, false, Some(rich.entity_id()), cx)
                    }));
                }
                segments.insert(
                    (key, index),
                    FindSegment {
                        row: row_index,
                        text,
                        code,
                        rich,
                    },
                );
            }
        }
        if let Some(find) = &mut self.find {
            find._text_subscriptions = subscriptions;
            find.results.segments = segments;
            find.results.pending_query_reveal.clear();
        }
        self.refresh_find_matches(false, true, None, cx);
    }

    fn refresh_find_matches(
        &mut self,
        query_changed: bool,
        rebuilt: bool,
        changed_rich: Option<gpui::EntityId>,
        cx: &mut Context<Self>,
    ) {
        let Some(find) = &mut self.find else { return };
        let query = find.input.read(cx).value();
        let needle: Vec<_> = if query.trim().is_empty() {
            Vec::new()
        } else {
            query.chars().flat_map(char::to_lowercase).collect()
        };
        let mut matches = Vec::new();
        for (key, segment) in &find.results.segments {
            let text = segment
                .rich
                .as_ref()
                .map(|rich| rich.read(cx).rendered_text());
            for range in find_ranges(
                text.as_ref()
                    .map_or(segment.text.as_str(), |text| text.as_str()),
                &needle,
            ) {
                matches.push(FindMatch {
                    row: segment.row,
                    segment: *key,
                    range,
                });
            }
        }
        matches.sort_by_key(|item| (item.row, item.segment.1, item.range.start));
        if query_changed {
            find.results.pending_query_reveal.clear();
            if !needle.is_empty() && matches.is_empty() {
                find.results.pending_query_reveal.extend(
                    find.results.segments.values().filter_map(|segment| {
                        let rich = segment.rich.as_ref()?;
                        rich.read(cx).is_parsing().then(|| rich.entity_id())
                    }),
                );
            }
        }
        let pending_match = changed_rich
            .filter(|id| find.results.pending_query_reveal.contains(id))
            .and_then(|id| {
                matches.iter().position(|item| {
                    find.results
                        .segments
                        .get(&item.segment)
                        .and_then(|segment| segment.rich.as_ref())
                        .is_some_and(|rich| rich.entity_id() == id)
                })
            });
        if let Some(id) = changed_rich
            && find
                .results
                .segments
                .values()
                .filter_map(|segment| segment.rich.as_ref())
                .any(|rich| rich.entity_id() == id && !rich.read(cx).is_parsing())
        {
            find.results.pending_query_reveal.remove(&id);
        }
        if matches == find.results.matches && !rebuilt && pending_match.is_none() {
            return;
        }
        let selected = find.results.matches.get(find.results.selected);
        let selected = if query_changed {
            0
        } else if let Some(index) = pending_match {
            index
        } else {
            selected
                .and_then(|selected| {
                    matches.iter().position(|item| {
                        item.segment == selected.segment && item.range == selected.range
                    })
                })
                .unwrap_or(0)
        };
        let reveal = query_changed || pending_match.is_some();
        if reveal && !matches.is_empty() {
            find.results.pending_query_reveal.clear();
        }
        find.results.matches = matches;
        find.results.selected = selected;
        self.apply_find_highlights(cx);
        if reveal {
            self.reveal_find_match(cx);
        }
        cx.notify();
    }

    fn move_find_match(&mut self, previous: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.results.pending_query_reveal.clear();
        let count = find.results.matches.len();
        if count == 0 {
            return;
        }
        find.results.selected = if previous {
            (find.results.selected + count - 1) % count
        } else {
            (find.results.selected + 1) % count
        };
        self.apply_find_highlights(cx);
        self.reveal_find_match(cx);
        cx.notify();
    }

    fn apply_find_highlights(&self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        for (key, segment) in &find.results.segments {
            if let Some(rich) = &segment.rich {
                let highlights = find
                    .results
                    .ranges(*key, cx)
                    .into_iter()
                    .map(|(range, style)| {
                        RangeHighlight::new(range, style.background_color.unwrap_or_default())
                    });
                rich.update(cx, |state, cx| {
                    if let Err(error) = state.set_range_highlights(highlights, cx) {
                        tracing::warn!(?error, "Could not highlight transcript search matches");
                    }
                });
            }
        }
    }

    fn reveal_find_match(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let Some(selected) = find.results.matches.get(find.results.selected) else {
            return;
        };
        let (row, segment_key, range) = (selected.row, selected.segment, selected.range.clone());
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.reveal_item(self, row, cx);
        if let Some(rich) = self
            .find
            .as_ref()
            .and_then(|find| find.results.segments.get(&segment_key))
            .and_then(|segment| segment.rich.as_ref())
        {
            rich.update(cx, |state, cx| {
                if let Err(error) = state.reveal_range(range, cx) {
                    tracing::warn!(?error, "Could not reveal transcript search match");
                }
            });
        }
    }

    pub(super) fn render_find(&self, cx: &mut Context<Self>) -> gpui::Div {
        let Some(find) = &self.find else {
            return gpui::div();
        };
        let input_id = find.input.entity_id();
        let target = self.target;
        let owns_find = move |view: &Self| {
            view.target == target
                && view
                    .find
                    .as_ref()
                    .is_some_and(|find| find.input.entity_id() == input_id)
        };
        let count = find.results.matches.len();
        let position = if count == 0 {
            0
        } else {
            find.results.selected + 1
        };
        gpui::div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.hull_theme().border)
            .child(
                crate::components::search_input(Input::new(&find.input), cx)
                    .aria_label("Find in loaded messages")
                    .w_full(),
            )
            .child(
                gpui::div()
                    .flex_shrink_0()
                    .text_color(cx.hull_theme().text_muted)
                    .child(format!("{position} of {count} · loaded messages")),
            )
            .child(
                crate::components::action_button_with_style(
                    format!("transcript-find-previous-{target:?}-{input_id:?}"),
                    crate::components::ActionButtonStyle::icon(
                        crate::components::ButtonTone::Default,
                        crate::components::ButtonSize::Compact,
                    ),
                )
                .icon(IconName::ChevronUp)
                .tooltip("Previous match (Shift-Enter)")
                .accessibility_label("Previous match")
                .disabled(count == 0)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if owns_find(this) {
                        this.move_find_match(true, cx);
                    }
                })),
            )
            .child(
                crate::components::action_button_with_style(
                    format!("transcript-find-next-{target:?}-{input_id:?}"),
                    crate::components::ActionButtonStyle::icon(
                        crate::components::ButtonTone::Default,
                        crate::components::ButtonSize::Compact,
                    ),
                )
                .icon(IconName::ChevronDown)
                .tooltip("Next match (Enter)")
                .accessibility_label("Next match")
                .disabled(count == 0)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if owns_find(this) {
                        this.move_find_match(false, cx);
                    }
                })),
            )
            .child(
                crate::components::action_button_with_style(
                    format!("transcript-find-close-{target:?}-{input_id:?}"),
                    crate::components::ActionButtonStyle::icon(
                        crate::components::ButtonTone::Default,
                        crate::components::ButtonSize::Compact,
                    ),
                )
                .icon(IconName::Close)
                .tooltip("Close Find (Esc)")
                .accessibility_label("Close Find")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if owns_find(this) {
                        this.close_find(window, cx);
                    }
                })),
            )
    }
}

impl FindResults {
    pub(super) fn rich(
        &self,
        key: TranscriptMessageKey,
        segment: usize,
    ) -> Option<&Entity<TextViewState>> {
        self.segments
            .get(&(key, segment))
            .and_then(|segment| segment.rich.as_ref())
    }

    pub(super) fn code_ranges(
        &self,
        key: TranscriptMessageKey,
        index: usize,
        cx: &gpui::App,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.segments
            .iter()
            .find(|(segment_key, segment)| segment_key.0 == key && segment.code == Some(index))
            .map_or_else(Vec::new, |(key, _)| self.ranges(*key, cx))
    }

    pub(super) fn ranges(
        &self,
        key: SegmentKey,
        cx: &gpui::App,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.matches
            .iter()
            .enumerate()
            .filter(|(_, item)| item.segment == key)
            .map(|(index, item)| {
                (
                    item.range.clone(),
                    HighlightStyle {
                        background_color: Some(
                            cx.hull_theme()
                                .chat_find_highlight(index == self.selected)
                                .into(),
                        ),
                        ..Default::default()
                    },
                )
            })
            .collect()
    }
}

fn find_ranges(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let folded: Vec<_> = text
        .char_indices()
        .flat_map(|(start, character)| {
            let end = start + character.len_utf8();
            character
                .to_lowercase()
                .map(move |scalar| (scalar, start, end))
        })
        .collect();
    let mut matches = Vec::new();
    let mut next_scalar = 0;
    let mut previous_end = 0;
    for (index, window) in folded.windows(needle.len()).enumerate() {
        if index < next_scalar
            || !window
                .iter()
                .map(|(scalar, _, _)| *scalar)
                .eq(needle.iter().copied())
        {
            continue;
        }
        if let (Some(first), Some(last)) = (window.first(), window.last())
            && first.1 >= previous_end
        {
            previous_end = last.2;
            matches.push(first.1..last.2);
            next_scalar = index + needle.len();
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::super::{TranscriptRow, TranscriptRowKind};
    use super::*;
    use crate::seat_view::SeatViewTarget;
    use hull_core::{ContentBlock, Message, MessageId, Role, RunId};
    use hull_runtime::TranscriptMessageBlock;

    #[test]
    fn case_insensitive_find_keeps_unicode_byte_boundaries() {
        let text = "Écho éCHO café İ";
        let ranges = find_ranges(text, &['é', 'c', 'h', 'o']);
        assert_eq!(ranges.len(), 2);
        assert_eq!(
            ranges
                .iter()
                .map(|range| text.get(range.clone()).unwrap())
                .collect::<Vec<_>>(),
            vec!["Écho", "éCHO"]
        );
        assert_eq!(
            find_ranges(text, &['i', '\u{307}']),
            vec![text.len() - 2..text.len()]
        );
        assert!(find_ranges(text, &[]).is_empty());
        assert_eq!(find_ranges("aaaa", &['a', 'a']), vec![0..2, 2..4]);
    }

    #[test]
    fn find_matches_a_prefix_of_unicode_lowercase_expansion() {
        let text = "before İ after";
        let start = text.find('İ').unwrap();
        assert_eq!(
            find_ranges(text, &['i']),
            vec![start..start + 'İ'.len_utf8()]
        );
        assert_eq!(
            find_ranges(text, &['i', '\u{307}']),
            vec![start..start + 'İ'.len_utf8()]
        );
        assert!(find_ranges(text, &['i', 'x']).is_empty());
        assert_eq!(
            find_ranges(text, &['\u{307}']),
            vec![start..start + 'İ'.len_utf8()]
        );
        assert_eq!(find_ranges("İ İ", &['\u{307}']), vec![0..2, 3..5]);
        assert_eq!(find_ranges("İİ", &['i']), vec![0..2, 2..4]);
        assert_eq!(find_ranges("İİ", &['\u{307}', 'i']), vec![0..4]);
        assert!(find_ranges(text, &[]).is_empty());
    }

    #[gpui::test]
    #[expect(
        clippy::too_many_lines,
        reason = "Exercises pending, canceled and no-hit parse paths."
    )]
    async fn pending_markdown_find_reveals_only_the_live_query(test_cx: &mut gpui::TestAppContext) {
        test_cx.executor().allow_parking();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(true);
        });
        let directory = tempfile::tempdir().unwrap();
        let host = crate::runtime_data::test_support::start_test_host(directory.path().to_owned())
            .unwrap();
        for (text, cancel, expected_match) in [
            ("unique-target", false, true),
            ("unique-target", true, true),
            ("different-text", false, false),
        ] {
            let data = host.data();
            let target = SeatViewTarget {
                project: None,
                seat: data.hull_seat_id(),
            };
            let run = RunId::new();
            let body = format!("{} {text}", "ordinary words ".repeat(600));
            let (view, window) = test_cx.add_window_view(move |window, cx| {
                let mut view = TranscriptView::new(data, target, "Hull".into(), None, window, cx);
                view.load_task = None;
                view.error = None;
                view.run = Some(run);
                view.rows = (0..30)
                    .map(|sequence| TranscriptRow {
                        run,
                        kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                            sequence,
                            message: Message::new(
                                MessageId::new(),
                                Role::Assistant,
                                vec![ContentBlock::Text {
                                    text: if sequence == 0 {
                                        body.clone()
                                    } else {
                                        format!("Message {sequence}")
                                    },
                                }],
                            ),
                            committed_at: None,
                        }),
                    })
                    .collect();
                view.list.reset(view.rows.len());
                view
            });
            let before = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let before = view.read(cx).list.logical_scroll_top().item_ix;
                view.update(cx, |view, cx| {
                    view.open_find(window, cx);
                    let find = view.find.as_ref().unwrap();
                    assert!(
                        find.results
                            .segments
                            .values()
                            .filter_map(|segment| segment.rich.as_ref())
                            .any(|rich| rich.read(cx).is_parsing())
                    );
                    let input = find.input.clone();
                    input.update(cx, |input, cx| {
                        input.set_value("unique-target", window, cx);
                        cx.emit(InputEvent::Change);
                    });
                    assert!(view.find.as_ref().unwrap().results.matches.is_empty());
                });
                before
            });
            if cancel {
                window.update(|_, cx| {
                    view.update(cx, |view, cx| {
                        assert!(
                            !view
                                .find
                                .as_ref()
                                .unwrap()
                                .results
                                .pending_query_reveal
                                .is_empty()
                        );
                        view.move_find_match(false, cx);
                    });
                });
            }
            assert!(before > 0, "matching row starts outside the viewport");
            let rich_segments: Vec<_> = window.update(|_, cx| {
                view.read(cx)
                    .find
                    .as_ref()
                    .unwrap()
                    .results
                    .segments
                    .values()
                    .filter_map(|segment| segment.rich.clone())
                    .collect()
            });
            for rich in rich_segments {
                window
                    .condition(&rich, |state, _| !state.is_parsing())
                    .await;
            }
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                let view = view.read(cx);
                let results = &view.find.as_ref().unwrap().results;
                assert_eq!(!results.matches.is_empty(), expected_match);
                let after = view.list.logical_scroll_top().item_ix;
                if expected_match && !cancel {
                    assert_eq!(results.matches[results.selected].row, 0);
                    assert!(after < before, "explicit query reveals its parsed match");
                } else {
                    assert_eq!(after, before, "no hit or newer navigation must not scroll");
                }
            });
        }
    }

    #[gpui::test]
    fn find_searches_rendered_markdown_and_code_and_wraps(test_cx: &mut gpui::TestAppContext) {
        use gpui::InputEvent as _;

        test_cx.update(crate::theme::init_test_app);
        let directory = tempfile::tempdir().unwrap();
        let host = crate::runtime_data::test_support::start_test_host(directory.path().to_owned())
            .unwrap();
        let data = host.data();
        let target = SeatViewTarget {
            project: None,
            seat: data.hull_seat_id(),
        };
        let run = RunId::new();
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            let mut view = TranscriptView::new(data, target, "Hull".into(), None, window, cx);
            view.load_task = None;
            view.error = None;
            view.run = Some(run);
            view.rows = vec![TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                    sequence: 1,
                    message: Message::new(
                        MessageId::new(),
                        Role::Assistant,
                        vec![ContentBlock::Text {
                            text:
                                "**Écho** [écho](https://example.com)\n```rust\nlet écho = 1;\n```"
                                    .into(),
                        }],
                    ),
                    committed_at: None,
                }),
            }];
            view.list.reset(view.rows.len());
            view
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.open_find(window, cx);
                let input = view.find.as_ref().unwrap().input.clone();
                input.update(cx, |input, cx| {
                    input.set_value("éCHO", window, cx);
                    cx.emit(InputEvent::Change);
                });
            })
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        });
        window.update(|window, cx| {
            let position = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|item| item.label() == Some("Close Find"))
                .unwrap()
                .bounds()
                .center();
            window.dispatch_event(
                gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            let old_input = view.read(cx).find.as_ref().unwrap().input.entity_id();
            view.update(cx, |view, cx| {
                assert!(view.close_find(window, cx));
                view.open_find(window, cx);
            });
            let new_input = view.read(cx).find.as_ref().unwrap().input.entity_id();
            assert_ne!(old_input, new_input);
            window.dispatch_event(
                gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            view.update(cx, |view, cx| {
                let input = view
                    .find
                    .as_ref()
                    .expect("replacement Find remains open")
                    .input
                    .clone();
                assert_eq!(input.entity_id(), new_input);
                input.update(cx, |input, cx| {
                    input.set_value("éCHO", window, cx);
                    cx.emit(InputEvent::Change);
                });
            });
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                let input = view.find.as_ref().unwrap().input.clone();
                assert_eq!(view.find.as_ref().unwrap().results.matches.len(), 3);
                input.update(cx, |_, cx| {
                    cx.emit(InputEvent::PressEnter {
                        secondary: false,
                        shift: true,
                    })
                });
                let _ = window;
            })
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                assert_eq!(view.find.as_ref().unwrap().results.selected, 2);
                let selected = view.find.as_ref().unwrap().results.matches[2].clone();
                view.rows.insert(
                    0,
                    TranscriptRow {
                        run,
                        kind: TranscriptRowKind::Block(TranscriptMessageBlock {
                            sequence: 0,
                            message: Message::new(
                                MessageId::new(),
                                Role::User,
                                vec![ContentBlock::Text {
                                    text: "écho older".into(),
                                }],
                            ),
                            committed_at: None,
                        }),
                    },
                );
                view.list.splice(0..0, 1);
                view.rebuild_find(cx);
                let results = &view.find.as_ref().unwrap().results;
                let current = &results.matches[results.selected];
                assert_eq!(current.segment, selected.segment);
                assert_eq!(current.range, selected.range);
                assert_eq!(current.row, selected.row + 1);
                let input = view.find.as_ref().unwrap().input.clone();
                input.update(cx, |input, cx| {
                    input.set_value(" ", window, cx);
                    cx.emit(InputEvent::Change);
                });
            })
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.find.as_ref().unwrap().results.matches.is_empty());
                let input = view.find.as_ref().unwrap().input.clone();
                input.update(cx, |input, cx| {
                    input.set_value("https://example.com", window, cx);
                    cx.emit(InputEvent::Change);
                });
            })
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                assert!(view.find.as_ref().unwrap().results.matches.is_empty());
                assert!(view.close_find(window, cx));
                assert!(view.find.is_none());
            })
        });
    }
}
