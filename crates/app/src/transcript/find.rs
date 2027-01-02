use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    rc::Rc,
};

use gpui::{
    Bounds, Context, Div, Entity, FocusHandle, Focusable, HighlightStyle, Subscription, Task,
    TextLayout, Window, div, prelude::*, px, size,
};
use gpui_component::{
    Disableable, ElementExt as _, IconName,
    input::{Input, InputEvent, InputState},
    text::{RangeHighlight, TextViewState},
};

use super::{TranscriptMessageKey, TranscriptView, presentation, transcript_error_copy};
use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT, META_SIZE, spacing};
use hull_core::RunId;

const FIND_WIDTH: f32 = 372.;
const FIND_HEIGHT: f32 = 40.;
pub(super) const FIND_CLEARANCE: f32 = FIND_HEIGHT + 2. * spacing::XS;

type SegmentKey = (TranscriptMessageKey, usize);

pub(super) struct FindState {
    pub(super) input: Entity<InputState>,
    _input_subscription: Subscription,
    _text_subscriptions: Vec<Subscription>,
    previous_focus: Option<FocusHandle>,
    /// Shared with the list renderer, so a frame takes a handle instead of a copy.
    pub(super) results: Rc<FindResults>,
    pub(super) older: OlderMatches,
    /// The older run being loaded so its match can be shown.
    pub(super) jump: Option<RunId>,
}

/// One entry per saved-chat match that is not visible yet, newest first.
#[derive(Default)]
pub(super) struct OlderMatches {
    query: String,
    pub(super) runs: VecDeque<RunId>,
    cursor: Option<String>,
    exhausted: bool,
    searching: bool,
    /// Why the last saved-chat search failed; shown in the find bar, and Enter retries.
    error: Option<&'static str>,
    task: Option<Task<()>>,
}

#[derive(Clone, Default)]
pub(super) struct FindResults {
    segments: HashMap<SegmentKey, FindSegment>,
    pub(super) matches: Vec<FindMatch>,
    pub(super) selected: usize,
    /// The query changed, but a message before its first match is still parsing.
    reveal_pending: bool,
    /// The selected match in plain text or code, until the frame that draws it scrolls there.
    pending_line: PendingLine,
}

type PendingLine = Rc<Cell<Option<(SegmentKey, usize)>>>;

/// `text`, scrolling the transcript to the line at `offset` the first time it is drawn.
pub(super) fn reveal_line(
    text: impl IntoElement,
    layout: TextLayout,
    offset: Option<usize>,
) -> Div {
    div().child(text).when_some(offset, |this, offset| {
        this.on_prepaint(move |_, window, _| {
            if let Some(origin) = layout.position_for_index(offset) {
                let height = layout.line_height();
                let line = Bounds::new(origin, size(px(1.), height));
                // Two lines to spare keep the match clear of the bottom fade.
                window.request_autoscroll(line.dilate(height * 2.));
            }
        })
    })
}

#[derive(Clone)]
struct FindSegment {
    row: usize,
    text: String,
    code: Option<usize>,
    rich: Option<Entity<TextViewState>>,
}

impl FindSegment {
    /// The rich view has not parsed its text yet.
    fn is_parsing(&self, cx: &gpui::App) -> bool {
        self.rich
            .as_ref()
            .is_some_and(|rich| rich.read(cx).rendered_text().source().is_empty())
    }

    /// This segment's matches, in the rendered text when it has a Markdown view.
    fn matches(&self, key: SegmentKey, needle: &[char], cx: &gpui::App) -> Vec<FindMatch> {
        let text = self.rich.as_ref().map(|rich| rich.read(cx).rendered_text());
        find_ranges(
            text.as_ref()
                .map_or(self.text.as_str(), |text| text.as_str()),
            needle,
        )
        .into_iter()
        .map(|range| FindMatch {
            row: self.row,
            segment: key,
            range,
        })
        .collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct FindMatch {
    pub(super) row: usize,
    segment: SegmentKey,
    range: Range<usize>,
}

impl TranscriptView {
    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let previous_focus = window.focused(cx);
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in this chat"));
            let subscription = cx.subscribe(&input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.build_find_segments(true, cx);
                    this.refresh_find_matches(true, true, None, cx);
                    this.reset_older_matches(cx);
                }
            });
            self.find = Some(FindState {
                input,
                _input_subscription: subscription,
                _text_subscriptions: Vec::new(),
                previous_focus,
                results: Rc::default(),
                older: OlderMatches::default(),
                jump: None,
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
        self.build_find_segments(false, cx);
        self.refresh_find_matches(false, true, None, cx);
        self.settle_older_matches();
        self.advance_jump(cx);
    }

    /// Collects the loaded text segments that can hold the query. Only those get a Markdown view
    /// to search and highlight; a view whose text is unchanged is kept, so typing does not parse
    /// it again. While typing, new views parse in the background: a letter in every message of a
    /// long chat would otherwise parse them all before the next keystroke.
    fn build_find_segments(&mut self, typing: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let query = find.input.read(cx).value().to_string();
        let words = query_words(&query);
        let results = Rc::make_mut(&mut find.results);
        let mut previous = std::mem::take(&mut results.segments);
        let mut segments = HashMap::new();
        let mut subscriptions = Vec::new();
        let rows: &[super::TranscriptRow] = if query.trim().is_empty() {
            &[]
        } else {
            &self.rows
        };
        for (row_index, row) in rows.iter().enumerate() {
            let Some(message) = row.message() else {
                continue;
            };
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
            let file_names = super::links::attached_file_names(message);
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
                if !may_hold(&text, &words, &query) {
                    continue;
                }
                let kept = previous
                    .remove(&(key, index))
                    .filter(|segment| segment.text == text)
                    .and_then(|segment| segment.rich);
                let rich = markdown.then(|| {
                    kept.unwrap_or_else(|| {
                        let source = super::links::linkify_paths(&text, &file_names);
                        cx.new(|cx| {
                            if !typing {
                                return TextViewState::markdown(&source, cx);
                            }
                            // Appended text is always parsed off the main thread.
                            let mut view = TextViewState::markdown("", cx);
                            view.push_str(&source, cx);
                            view
                        })
                    })
                });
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
        results.segments = segments;
        find._text_subscriptions = subscriptions;
    }

    /// Forgets saved-chat matches for the previous query; they are searched when Find moves past
    /// the loaded ones.
    fn reset_older_matches(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.jump = None;
        find.older = OlderMatches {
            query: find.input.read(cx).value().to_string(),
            ..OlderMatches::default()
        };
    }

    /// Reads saved-chat pages until one holds a match that is not visible, then jumps to it.
    fn fetch_older_page(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        find.older.searching = true;
        find.older.error = None;
        let (query, cursor) = (find.older.query.clone(), find.older.cursor.clone());
        let (data, target) = (self.data.clone(), self.target);
        find.older.task = Some(cx.spawn(async move |this, cx| {
            let result = data.search_seat_chat(target, query.clone(), cursor).await;
            this.update(cx, |this, cx| {
                if !this
                    .find
                    .as_ref()
                    .is_some_and(|find| find.older.query == query)
                {
                    return;
                }
                let loaded_match_runs: HashSet<_> = this
                    .find
                    .as_ref()
                    .into_iter()
                    .flat_map(|find| find.results.matches.iter())
                    .filter_map(|item| this.rows.get(item.row).map(|row| row.run))
                    .collect();
                let Some(find) = this.find.as_mut() else {
                    return;
                };
                find.older.task = None;
                match result {
                    Ok(page) => {
                        let candidates: Vec<_> =
                            page.matches.into_iter().map(|item| item.run_id).collect();
                        for run in candidates {
                            if this.run_descriptors.iter().any(|d| d.run == run)
                                && !loaded_match_runs.contains(&run)
                                && !find.older.runs.contains(&run)
                            {
                                find.older.runs.push_back(run);
                            }
                        }
                        find.older.exhausted = page.next_cursor.is_none();
                        find.older.cursor = page.next_cursor;
                        if find.older.runs.is_empty() && !find.older.exhausted {
                            this.fetch_older_page(cx);
                        } else {
                            find.older.searching = false;
                            this.jump_to_older_match(cx);
                        }
                    }
                    Err(error) => {
                        find.older.searching = false;
                        find.older.error = Some(transcript_error_copy(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Drops saved matches already visible, or exhausted runs whose page did not contain one.
    fn settle_older_matches(&mut self) {
        let loaded_matches: HashSet<_> = self
            .find
            .as_ref()
            .into_iter()
            .flat_map(|find| find.results.matches.iter())
            .filter_map(|item| self.rows.get(item.row).map(|row| row.run))
            .collect();
        let pageable: HashSet<_> = self
            .loaded_runs
            .iter()
            .filter(|loaded| loaded.page_load_state.is_loading() || loaded.has_unloaded_pages())
            .map(|loaded| loaded.metadata.run)
            .collect();
        let loaded_runs: HashSet<_> = self
            .loaded_runs
            .iter()
            .map(|loaded| loaded.metadata.run)
            .collect();
        let Some(find) = &mut self.find else { return };
        find.older.runs.retain(|run| {
            !loaded_matches.contains(run) && (pageable.contains(run) || !loaded_runs.contains(run))
        });
    }

    /// Loads the newest older run that holds a match, searching the saved chat first if none is
    /// known yet; Find shows its match once it arrives. Returns whether it took over the move.
    fn jump_to_older_match(&mut self, cx: &mut Context<Self>) -> bool {
        let can_search_saved_match = self.run_descriptors.iter().any(|descriptor| {
            self.loaded_runs
                .iter()
                .find(|loaded| loaded.metadata.run == descriptor.run)
                .is_none_or(|loaded| {
                    loaded.page_load_state.is_loading() || loaded.has_unloaded_pages()
                })
        });
        let Some(find) = &mut self.find else {
            return false;
        };
        let Some(run) = find.older.runs.front().copied() else {
            if find.older.searching {
                return true;
            }
            // A loaded run may still hold the saved match on a later transcript page, but do
            // not intercept ordinary Find wrapping once every saved page is already visible.
            let search = can_search_saved_match
                && !find.older.exhausted
                && !find.older.query.trim().is_empty();
            if search {
                self.fetch_older_page(cx);
            }
            return search;
        };
        find.older.runs.retain(|older| *older != run);
        find.jump = Some(run);
        self.advance_jump(cx);
        true
    }

    fn advance_jump(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.find.as_ref().and_then(|find| find.jump) else {
            return;
        };
        let loaded = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
            .map(|loaded| {
                (
                    loaded.page_load_state,
                    loaded.earlier_page(),
                    loaded.next_page(),
                )
            });
        if let Some((page_load_state, earlier, cursor)) =
            loaded.filter(|(state, ..)| state.first_page_loaded())
        {
            let last = self.find.as_ref().and_then(|find| {
                find.results
                    .matches
                    .iter()
                    .rposition(|item| self.rows.get(item.row).is_some_and(|row| row.run == run))
            });
            if let Some(index) = last {
                if let Some(find) = &mut self.find {
                    find.jump = None;
                    Rc::make_mut(&mut find.results).selected = index;
                }
                self.apply_find_highlights(cx);
                self.reveal_find_match(cx);
                cx.notify();
            } else if self.error.is_some() {
                if let Some(find) = &mut self.find {
                    find.jump = None;
                }
            } else if page_load_state == super::TranscriptPageLoadState::Loaded {
                if let Some(cursor) = earlier {
                    // The saved match is on a page dropped before the pages in memory.
                    self.load_run_page(run, cursor, cx);
                } else if let Some(cursor) = cursor {
                    // The saved match is in this run but not this page. Keep the jump pending
                    // until the matching page arrives or the run is exhausted.
                    self.load_run_page(run, Some(cursor), cx);
                } else if let Some(find) = &mut self.find {
                    find.jump = None;
                }
            }
        } else if self.error.is_some()
            || !self
                .run_descriptors
                .iter()
                .any(|descriptor| descriptor.run == run)
        {
            if let Some(find) = &mut self.find {
                find.jump = None;
            }
        } else if loaded.is_none()
            && self.history_load_state == super::TranscriptHistoryLoadState::Loaded
            && !self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.page_load_state.is_loading())
            && let Some(metadata) = self
                .run_descriptors
                .iter()
                .find(|descriptor| descriptor.run == run)
                .cloned()
        {
            // Load only the run holding the match; runs between stay in the saved transcript.
            self.insert_loaded_run(metadata, 0, cx);
            self.load_run_page(run, None, cx);
        }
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
        // A view that only repainted its highlights, or parsed its text, changes at most its
        // own matches. Reading every segment again each time grows with the square of the chat.
        let changed = changed_rich.filter(|_| !rebuilt).and_then(|id| {
            find.results.segments.iter().find(|(_, segment)| {
                segment
                    .rich
                    .as_ref()
                    .is_some_and(|rich| rich.entity_id() == id)
            })
        });
        let changed = changed.map(|(key, segment)| {
            let span = find.results.span(segment.row, key.1);
            (*key, span, segment.matches(*key, &needle, cx))
        });
        if let Some((_, span, fresh)) = &changed
            && find.results.matches[span.clone()] == fresh[..]
            && !find.results.reveal_pending
        {
            return;
        }
        let results = Rc::make_mut(&mut find.results);
        let previous = results.matches.get(results.selected).cloned();
        let (matches, changed, unchanged) = match changed {
            Some((key, span, fresh)) => {
                let unchanged = results.matches[span.clone()] == fresh[..];
                let mut matches = std::mem::take(&mut results.matches);
                matches.splice(span, fresh);
                (matches, Some(key), unchanged)
            }
            None => {
                let mut matches: Vec<_> = results
                    .segments
                    .iter()
                    .flat_map(|(key, segment)| segment.matches(*key, &needle, cx))
                    .collect();
                matches.sort_by_key(|item| (item.row, item.segment.1, item.range.start));
                let unchanged = matches == results.matches;
                (matches, None, unchanged)
            }
        };
        let seeking = query_changed || results.reveal_pending;
        // The first match in reading order is known once nothing before it is still parsing.
        let waiting = seeking
            && !needle.is_empty()
            && results.segments.iter().any(|(key, segment)| {
                matches
                    .first()
                    .is_none_or(|first| (segment.row, key.1) < (first.row, first.segment.1))
                    && segment.is_parsing(cx)
            });
        let reveal = seeking && !waiting;
        let settles = results.reveal_pending && reveal;
        results.reveal_pending = waiting;
        if unchanged && !rebuilt && !settles {
            results.matches = matches;
            return;
        }
        let selected = if seeking {
            0
        } else {
            previous
                .as_ref()
                .and_then(|selected| {
                    matches.iter().position(|item| {
                        item.segment == selected.segment && item.range == selected.range
                    })
                })
                .unwrap_or(0)
        };
        results.matches = matches;
        results.selected = selected;
        match changed {
            Some(changed) => {
                let selected = results.matches.get(selected).map(|item| item.segment);
                for key in [Some(changed), previous.map(|item| item.segment), selected]
                    .into_iter()
                    .flatten()
                {
                    self.highlight_find_segment(key, cx);
                }
            }
            None => self.apply_find_highlights(cx),
        }
        if reveal {
            self.reveal_find_match(cx);
        }
        cx.notify();
    }

    pub(super) fn move_find_match(&mut self, previous: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        Rc::make_mut(&mut find.results).reveal_pending = false;
        let count = find.results.matches.len();
        if (count == 0 || (previous && find.results.selected == 0)) && self.jump_to_older_match(cx)
        {
            return;
        }
        let Some(find) = &mut self.find else { return };
        if count == 0 {
            return;
        }
        let results = Rc::make_mut(&mut find.results);
        let left = results
            .matches
            .get(results.selected)
            .map(|item| item.segment);
        results.selected = if previous {
            (results.selected + count - 1) % count
        } else {
            (results.selected + 1) % count
        };
        let entered = results
            .matches
            .get(results.selected)
            .map(|item| item.segment);
        if let Some(left) = left.filter(|left| Some(*left) != entered) {
            self.highlight_find_segment(left, cx);
        }
        if let Some(entered) = entered {
            self.highlight_find_segment(entered, cx);
        }
        self.reveal_find_match(cx);
        cx.notify();
    }

    fn apply_find_highlights(&self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        for key in find.results.segments.keys() {
            self.highlight_find_segment(*key, cx);
        }
    }

    fn highlight_find_segment(&self, key: SegmentKey, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let Some(rich) = find.results.rich(key.0, key.1) else {
            return;
        };
        let highlights = find
            .results
            .ranges(key, cx)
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

    fn reveal_find_match(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let results = Rc::make_mut(&mut find.results);
        let Some(selected) = results.matches.get(results.selected) else {
            return;
        };
        let (row, segment, range) = (selected.row, selected.segment, selected.range.clone());
        let rich = results.rich(segment.0, segment.1).cloned();
        // A Markdown view reveals its own line; other text is asked for when it is next drawn.
        results
            .pending_line
            .set(rich.is_none().then_some((segment, range.start)));
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.show_item(self, row, cx);
        if let Some(rich) = rich {
            rich.update(cx, |state, cx| {
                if let Err(error) = state.reveal_range(range, cx) {
                    tracing::warn!(?error, "Could not reveal transcript search match");
                }
            });
        }
    }

    pub(super) fn render_find(&self, cx: &mut Context<Self>) -> Option<Div> {
        let find = self.find.as_ref()?;
        let input_id = find.input.entity_id();
        let target = self.target;
        let owns_find = move |view: &Self| {
            view.target == target
                && view
                    .find
                    .as_ref()
                    .is_some_and(|find| find.input.entity_id() == input_id)
        };
        let loaded_count = find.results.matches.len();
        let count = loaded_count + find.older.runs.len();
        let position = if loaded_count == 0 {
            0
        } else {
            find.results.selected + 1
        };
        let theme = cx.hull_theme();
        let status = if find.older.searching {
            Some("Searching earlier messages…")
        } else {
            find.older.error
        };
        let count_label = format!("{position} of {count}");
        let panel = crate::components::raised_surface(theme)
            .debug_selector(|| "chat-find".to_owned())
            .occlude()
            .w_full()
            .max_w(px(FIND_WIDTH))
            .h(px(FIND_HEIGHT))
            .rounded(px(FIND_HEIGHT / 2.))
            .shadow(gpui_component::popover_shadow(
                gpui::transparent_black(),
                1.,
            ))
            .flex()
            .items_center()
            .gap(px(spacing::XXS))
            // The surface border already contributes one point to the left inset.
            .pl(px((FIND_HEIGHT - CONTROL_HEIGHT) / 2. - 1.))
            .pr(px(spacing::ICON_GAP))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .capture_action(cx.listener(
                        move |this, action: &gpui_component::input::Enter, window, cx| {
                            if owns_find(this)
                                && this
                                    .find
                                    .as_ref()
                                    .is_some_and(|find| !find.input.read(cx).is_composing())
                            {
                                this.move_find_match(action.shift, cx);
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .child(
                        crate::components::settings_search_input(Input::new(&find.input), cx)
                            .rounded(px(CONTROL_HEIGHT / 2.))
                            .aria_label("Find in this chat")
                            .w_full(),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(52.))
                    .text_center()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(count_label),
            )
            .child(
                crate::components::action_button(
                    format!("transcript-find-previous-{target:?}-{input_id:?}"),
                    crate::components::ActionVariant::Quiet,
                    crate::components::ActionSize::Small,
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
                crate::components::action_button(
                    format!("transcript-find-next-{target:?}-{input_id:?}"),
                    crate::components::ActionVariant::Quiet,
                    crate::components::ActionSize::Small,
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
                crate::components::action_button(
                    format!("transcript-find-close-{target:?}-{input_id:?}"),
                    crate::components::ActionVariant::Quiet,
                    crate::components::ActionSize::Small,
                )
                .icon(IconName::Close)
                .tooltip("Close Find (Esc)")
                .accessibility_label("Close Find")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if owns_find(this) {
                        this.close_find(window, cx);
                    }
                })),
            );
        Some(
            div()
                .absolute()
                .top(px(self.title_strip_inset() + spacing::XS))
                .left(px(spacing::MD))
                .right(px(spacing::MD))
                .flex()
                .flex_col()
                .items_end()
                .child(panel)
                .children(status.map(|message| {
                    crate::components::raised_surface(theme)
                        .px(px(spacing::XS))
                        .py(px(spacing::XXS))
                        .text_size(px(META_SIZE))
                        .child(message)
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

    /// `rich`, once it has something to show.
    pub(super) fn parsed_rich(
        &self,
        key: TranscriptMessageKey,
        segment: usize,
        cx: &gpui::App,
    ) -> Option<&Entity<TextViewState>> {
        let segment = self.segments.get(&(key, segment))?;
        segment.rich.as_ref().filter(|_| !segment.is_parsing(cx))
    }

    /// Where the line to reveal starts in a plain text segment, once.
    pub(super) fn take_line(&self, key: TranscriptMessageKey, segment: usize) -> Option<usize> {
        self.take_line_where(|pending| pending == (key, segment))
    }

    pub(super) fn take_code_line(&self, key: TranscriptMessageKey, index: usize) -> Option<usize> {
        self.take_line_where(|pending| {
            pending.0 == key
                && self
                    .segments
                    .get(&pending)
                    .is_some_and(|segment| segment.code == Some(index))
        })
    }

    fn take_line_where(&self, matches: impl Fn(SegmentKey) -> bool) -> Option<usize> {
        let (key, offset) = self.pending_line.get()?;
        matches(key).then(|| {
            self.pending_line.set(None);
            offset
        })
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
            .map_or_default(|(key, _)| self.ranges(*key, cx))
    }

    /// Where a segment's matches sit in `matches`, which is ordered by row and then segment.
    fn span(&self, row: usize, segment: usize) -> Range<usize> {
        let order = (row, segment);
        let start = self
            .matches
            .partition_point(|item| (item.row, item.segment.1) < order);
        let end = self
            .matches
            .partition_point(|item| (item.row, item.segment.1) <= order);
        start..end
    }

    pub(super) fn ranges(
        &self,
        key: SegmentKey,
        cx: &gpui::App,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(segment) = self.segments.get(&key) else {
            return Vec::new();
        };
        let span = self.span(segment.row, key.1);
        span.clone()
            .zip(&self.matches[span])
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

/// The query's lower-cased words. Markdown rendering drops markup characters but keeps words, so a
/// segment missing any of them cannot match.
fn query_words(query: &str) -> Vec<String> {
    query
        .chars()
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn folded(text: &str) -> String {
    // Same result, many times faster for the usual ASCII message.
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars().flat_map(char::to_lowercase).collect()
    }
}

fn may_hold(text: &str, words: &[String], query: &str) -> bool {
    let folded = folded(text);
    if words.is_empty() {
        return folded.contains(&self::folded(query.trim()));
    }
    words.iter().all(|word| folded.contains(word.as_str()))
}

fn find_ranges(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    let mut matches: Vec<Range<usize>> = Vec::new();
    if needle.is_empty() {
        return matches;
    }
    // Many times faster, and the same offsets: ASCII lower-casing never moves a byte.
    if text.is_ascii() && needle.iter().all(char::is_ascii) {
        let needle: String = needle.iter().collect();
        return text
            .to_ascii_lowercase()
            .match_indices(&needle)
            .map(|(start, found)| start..start + found.len())
            .collect();
    }
    for (start, _) in text.char_indices() {
        if matches.last().is_some_and(|last| start < last.end) {
            continue;
        }
        let mut scalars = text[start..]
            .char_indices()
            .flat_map(|(offset, character)| {
                let end = start + offset + character.len_utf8();
                character.to_lowercase().map(move |scalar| (scalar, end))
            });
        let mut end = start;
        if needle.iter().all(|expected| {
            scalars.next().is_some_and(|(scalar, next)| {
                end = next;
                scalar == *expected
            })
        }) {
            matches.push(start..end);
        }
    }
    matches
}
