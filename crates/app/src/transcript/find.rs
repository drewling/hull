use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    rc::Rc,
};

use gpui::{
    Context, Entity, FocusHandle, Focusable, HighlightStyle, Subscription, Task, Window, prelude::*,
};
use gpui_component::{
    Disableable, IconName,
    input::{Input, InputEvent, InputState},
    text::{RangeHighlight, TextViewState},
};

use super::{TranscriptMessageKey, TranscriptView, presentation, transcript_error_copy};
use crate::theme::ActiveHullTheme as _;
use hull_core::RunId;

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
    pending_query_reveal: HashSet<gpui::EntityId>,
}

#[derive(Clone)]
struct FindSegment {
    row: usize,
    text: String,
    code: Option<usize>,
    rich: Option<Entity<TextViewState>>,
}

impl FindSegment {
    /// The rich view still shows an older parse than the text it was given.
    fn is_parsing(&self, cx: &gpui::App) -> bool {
        self.rich
            .as_ref()
            .is_some_and(|rich| rich.read(cx).rendered_text().source() != self.text)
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
            let subscription = cx.subscribe(&input, |this, _, event, cx| match event {
                InputEvent::Change => {
                    this.build_find_segments(cx);
                    this.refresh_find_matches(true, true, None, cx);
                    this.reset_older_matches(cx);
                }
                InputEvent::PressEnter { shift, .. } => this.move_find_match(*shift, cx),
                _ => {}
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
        self.build_find_segments(cx);
        self.refresh_find_matches(false, true, None, cx);
        self.settle_older_matches();
        self.advance_jump(cx);
    }

    /// Collects the loaded text segments that can hold the query. Only those get a Markdown view
    /// to search and highlight; a view whose text is unchanged is kept, so typing does not parse
    /// it again.
    fn build_find_segments(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let query = find.input.read(cx).value().to_string();
        let words = query_words(&query);
        let results = Rc::make_mut(&mut find.results);
        let mut previous = std::mem::take(&mut results.segments);
        results.pending_query_reveal.clear();
        let mut segments = HashMap::new();
        let mut subscriptions = Vec::new();
        let rows: &[super::TranscriptRow] = if query.trim().is_empty() {
            &[]
        } else {
            &self.rows
        };
        for (row_index, row) in rows.iter().enumerate() {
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
                if !may_hold(&text, &words, &query) {
                    continue;
                }
                let kept = previous
                    .remove(&(key, index))
                    .filter(|segment| segment.text == text)
                    .and_then(|segment| segment.rich);
                let rich = markdown.then(|| {
                    kept.unwrap_or_else(|| {
                        cx.new(|cx| {
                            TextViewState::markdown(&super::links::linkify_paths(&text), cx)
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
        let results = Rc::make_mut(&mut find.results);
        let needle: Vec<_> = if query.trim().is_empty() {
            Vec::new()
        } else {
            query.chars().flat_map(char::to_lowercase).collect()
        };
        let mut matches = Vec::new();
        for (key, segment) in &results.segments {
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
            results.pending_query_reveal.clear();
            if !needle.is_empty() && matches.is_empty() {
                results
                    .pending_query_reveal
                    .extend(results.segments.values().filter_map(|segment| {
                        let rich = segment.rich.as_ref()?;
                        segment.is_parsing(cx).then(|| rich.entity_id())
                    }));
            }
        }
        let pending_match = changed_rich
            .filter(|id| results.pending_query_reveal.contains(id))
            .and_then(|id| {
                matches.iter().position(|item| {
                    results
                        .segments
                        .get(&item.segment)
                        .and_then(|segment| segment.rich.as_ref())
                        .is_some_and(|rich| rich.entity_id() == id)
                })
            });
        if let Some(id) = changed_rich
            && results.segments.values().any(|segment| {
                segment
                    .rich
                    .as_ref()
                    .is_some_and(|rich| rich.entity_id() == id)
                    && !segment.is_parsing(cx)
            })
        {
            results.pending_query_reveal.remove(&id);
        }
        if matches == results.matches && !rebuilt && pending_match.is_none() {
            return;
        }
        let selected = results.matches.get(results.selected);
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
            results.pending_query_reveal.clear();
        }
        results.matches = matches;
        results.selected = selected;
        self.apply_find_highlights(cx);
        if reveal {
            self.reveal_find_match(cx);
        }
        cx.notify();
    }

    pub(super) fn move_find_match(&mut self, previous: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        Rc::make_mut(&mut find.results).pending_query_reveal.clear();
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
        results.selected = if previous {
            (results.selected + count - 1) % count
        } else {
            (results.selected + 1) % count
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
        let loaded_count = find.results.matches.len();
        let count = loaded_count + find.older.runs.len();
        let position = if loaded_count == 0 {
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
                    .aria_label("Find in this chat")
                    .w_full(),
            )
            .child(
                gpui::div()
                    .flex_shrink_0()
                    .text_color(cx.hull_theme().text_muted)
                    .child(match (find.older.searching, find.older.error) {
                        (true, _) => {
                            format!("{position} of {count} · Searching earlier messages…")
                        }
                        (_, Some(error)) => format!("{position} of {count} · {error}"),
                        _ => format!("{position} of {count}"),
                    }),
            )
            .child(
                crate::components::action_button(
                    format!("transcript-find-previous-{target:?}-{input_id:?}"),
                    crate::components::ActionVariant::QuietIcon,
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
                    crate::components::ActionVariant::QuietIcon,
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
                    crate::components::ActionVariant::QuietIcon,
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

fn may_hold(text: &str, words: &[String], query: &str) -> bool {
    let folded: String = text.chars().flat_map(char::to_lowercase).collect();
    if words.is_empty() {
        let query: String = query.trim().chars().flat_map(char::to_lowercase).collect();
        return folded.contains(&query);
    }
    words.iter().all(|word| folded.contains(word.as_str()))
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
    use hull_core::TranscriptMessageBlock;
    use hull_core::{ContentBlock, Message, MessageId, Role, RunId};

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
                view.edit_rows(|rows| {
                    *rows = (0..30)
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
                        .collect()
                });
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
                        find.results.segments.is_empty(),
                        "an empty query parses nothing"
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
            window.update(|_, cx| {
                let results = &view.read(cx).find.as_ref().unwrap().results;
                assert!(results.matches.is_empty());
                // Only the long message holds the query, so only it gets a Markdown view.
                let segments: Vec<_> = results.segments.values().collect();
                assert_eq!(segments.len(), usize::from(expected_match));
                assert!(segments.iter().all(|segment| segment.is_parsing(cx)));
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
                    .filter_map(|segment| Some((segment.rich.clone()?, segment.text.clone())))
                    .collect()
            });
            for (rich, text) in rich_segments {
                window
                    .condition(&rich, |state, _| state.rendered_text().source() == text)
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
                    // Opening Find shrinks a tail-pinned viewport, which may move the top row down, never up.
                    assert!(
                        after >= before,
                        "no hit or newer navigation must not scroll"
                    );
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
            view.edit_rows(|rows| {
                *rows = vec![TranscriptRow {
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
                }]
            });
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
                view.edit_rows(|rows| {
                    rows.insert(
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
                    )
                });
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
