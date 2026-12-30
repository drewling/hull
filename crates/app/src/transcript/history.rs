mod fragments;

use super::*;
use crate::toast_stack::Failure;
use std::{collections::HashSet, ops::Range};

/// Rows the view may hold before it drops runs, then pages, away from the reading position.
pub(super) const MAX_LOADED_ROWS: usize = 200;
/// Runs and pages with a row this close to the top visible row stay loaded, and pages this close
/// to the reading position load again.
const NEARBY_ROWS: usize = 50;
/// How long a chat rests before it keeps only the rows near the reading position.
pub(super) const IDLE_RELEASE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// How long an older-history load runs before the status row says so.
const OLDER_RUN_STATUS_DELAY: std::time::Duration = std::time::Duration::from_millis(600);

impl TranscriptView {
    /// Shows the seat's last reading from before a restart without holding up the transcript.
    fn restore_context_usage(&mut self, cx: &mut Context<Self>) {
        let (target, data) = (self.target, self.data.clone());
        cx.spawn(async move |this, cx| {
            let restored = data
                .restore_context_usage(target)
                .await
                .inspect_err(|error| tracing::warn!(%error, "could not restore context usage"));
            // The view may already be closed.
            this.update(cx, |this, cx| {
                if restored.is_ok() && this.target == target {
                    this.refresh_context_usage(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn finish_initial_history(&mut self) {
        self.initial_history = InitialHistory::Loaded;
        if let Some(started) = self.history_started.take() {
            crate::timing::view_loaded("chat", started);
        }
    }

    pub(super) fn load_history(&mut self, cx: &mut Context<Self>) {
        if !self.history_lookup_allowed
            || self.history_load_state == TranscriptHistoryLoadState::Loading
        {
            return;
        }
        let target = self.target;
        let data = self.data.clone();
        if self.initial_history == InitialHistory::Pending {
            self.history_started = Some(std::time::Instant::now());
            self.restore_context_usage(cx);
        }
        self.history_load_state = TranscriptHistoryLoadState::Loading;
        self.error = None;
        self.failed_page = None;
        self.sync_error_toast(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = data.load_seat_transcript_runs(target).await;
            #[cfg(test)]
            super::tests::wait_descriptor_read((target.project, target.seat)).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                this.load_tasks.remove(&None);
                match result {
                    Ok(descriptors) => {
                        this.apply_run_descriptors(descriptors, cx);
                        let selected = this
                            .run
                            .filter(|run| {
                                this.loaded_runs
                                    .iter()
                                    .any(|loaded| loaded.metadata.run == *run)
                            })
                            .or_else(|| this.run_descriptors.first().map(|item| item.run));
                        if let Some(run) = selected {
                            this.run = Some(run);
                            let page_run = this
                                .run_descriptors
                                .first()
                                .map(|item| item.run)
                                .filter(|latest| {
                                    *latest != run
                                        && this
                                            .loaded_runs
                                            .iter()
                                            .find(|loaded| loaded.metadata.run == *latest)
                                            .is_none_or(|loaded| {
                                                loaded.page_load_state
                                                    == TranscriptPageLoadState::NotLoaded
                                            })
                                })
                                .unwrap_or(run);
                            if !this
                                .loaded_runs
                                .iter()
                                .any(|loaded| loaded.metadata.run == page_run)
                                && let Some(metadata) = this
                                    .run_descriptors
                                    .iter()
                                    .find(|item| item.run == page_run)
                                    .cloned()
                            {
                                let index = this.loaded_runs.len();
                                this.insert_loaded_run(metadata, index, cx);
                            }
                            this.load_run_page(page_run, None, cx);
                        } else {
                            this.finish_initial_history();
                        }
                        this.history_load_state = TranscriptHistoryLoadState::Loaded;
                        let loading = |this: &Self| {
                            this.loaded_runs
                                .iter()
                                .any(|loaded| loaded.page_load_state.is_loading())
                        };
                        // Refreshes wait for a page already loading, which may be an earlier
                        // one. A run with nothing saved yet starts no load, so go on to the next.
                        while !loading(this) && !this.pending_run_refreshes.is_empty() {
                            let run = this.pending_run_refreshes.remove(0);
                            this.refresh_run_content(run, cx);
                        }
                    }
                    Err(error) => {
                        if this.initial_history == InitialHistory::Pending {
                            this.initial_history = InitialHistory::Failed;
                            this.history_started = None;
                        }
                        this.error = Some(transcript_error_copy(&error));
                        this.error_owner = Failure::default();
                        this.history_load_state = TranscriptHistoryLoadState::NotLoaded;
                    }
                }
                if this.history_reload_pending
                    && !this
                        .loaded_runs
                        .iter()
                        .any(|loaded| loaded.page_load_state.is_loading())
                {
                    this.history_reload_pending = false;
                    this.load_history(cx);
                }
                this.restore_older_retry();
                this.sync_error_toast(cx);
                this.rebuild_find(cx);
                cx.notify();
            })
            .ok();
        });
        self.load_tasks.insert(None, task);
        self.rebuild_find(cx);
        cx.notify();
    }

    fn restore_older_retry(&mut self) {
        if self.history_load_state == TranscriptHistoryLoadState::Loaded
            && let OlderRunLoadState::Retry { run, error } = self.older_run_load_state
        {
            if !self
                .run_descriptors
                .get(self.next_older_run_index)
                .is_some_and(|item| item.run == run)
            {
                self.older_run_load_state = OlderRunLoadState::Idle;
            } else if self.error.is_none()
                && !self
                    .loaded_runs
                    .iter()
                    .any(|run| run.page_load_state.is_loading())
            {
                self.error = Some(error);
                self.error_owner = Failure::default();
                self.failed_page = Some((run, None));
            }
        }
    }

    fn apply_run_descriptors(
        &mut self,
        mut descriptors: Vec<SeatTranscriptRun>,
        cx: &mut Context<Self>,
    ) {
        // The list leaves out cleared and rewound runs, so they leave the chat too. A running
        // turn can be newer than the list.
        let gone: Vec<_> = self
            .loaded_runs
            .iter()
            .map(|loaded| &loaded.metadata)
            .filter(|loaded| {
                (Some(loaded.run) != self.run || loaded.state != Some(hull_core::RunState::Running))
                    && !descriptors.iter().any(|item| item.run == loaded.run)
            })
            .map(|loaded| loaded.run)
            .collect();
        for run in gone {
            self.remove_run(run);
            if self.run == Some(run) {
                self.run = None;
            }
        }
        let old_order = self.row_run_order();
        if let Some(run) = self.run
            && !descriptors.iter().any(|descriptor| descriptor.run == run)
            && let Some(active) = self
                .loaded_runs
                .iter()
                .find(|loaded| loaded.metadata.run == run)
        {
            let mut current_first = Vec::with_capacity(descriptors.len() + 1);
            current_first.push(active.metadata.clone());
            current_first.extend(descriptors);
            descriptors = current_first;
        }
        self.run_descriptors = descriptors;
        let updates: Vec<_> = self
            .loaded_runs
            .iter()
            .filter_map(|loaded| {
                self.run_descriptors
                    .iter()
                    .find(|descriptor| descriptor.run == loaded.metadata.run)
                    .map(|descriptor| merge_run_descriptor(&loaded.metadata, descriptor))
                    .filter(|descriptor| descriptor != &loaded.metadata)
            })
            .collect();
        for metadata in updates {
            if let Some(loaded) = self
                .loaded_runs
                .iter_mut()
                .find(|loaded| loaded.metadata.run == metadata.run)
            {
                loaded.metadata = metadata.clone();
            }
            self.replace_run_prompt_rows(metadata.run, cx);
        }
        for loaded in &mut self.loaded_runs {
            loaded.descriptor_index = self
                .run_descriptors
                .iter()
                .position(|descriptor| descriptor.run == loaded.metadata.run)
                .unwrap_or(usize::MAX);
        }
        self.loaded_runs
            .sort_by_key(|loaded| loaded.descriptor_index);
        if old_order != self.loaded_run_order() {
            self.reorder_run_rows();
        }
        if self.run.is_none() {
            self.run = self
                .run_descriptors
                .first()
                .map(|descriptor| descriptor.run);
        }
        self.recalculate_loaded_run_count();
    }

    /// Older history continues past the oldest loaded run; runs dropped between it and the newest
    /// load again when scrolled back to.
    pub(super) fn recalculate_loaded_run_count(&mut self) {
        self.next_older_run_index = self
            .loaded_runs
            .iter()
            .map(|loaded| loaded.descriptor_index)
            .filter(|index| *index < self.run_descriptors.len())
            .max()
            .map_or(0, |index| index + 1);
    }

    /// Keeps the loaded rows near the reading position. Past the limit, runs with no row
    /// near the top visible row are dropped, farthest first; the newest run, the active run and
    /// `keep` stay, but lose their far pages. Then a page or run missing beside the reading
    /// position loads from the saved transcript, so the conversation reads in order.
    pub(super) fn settle_working_set(&mut self, keep: Option<RunId>, cx: &mut Context<Self>) {
        self.release_rows_when_idle(cx);
        self.settle_within(MAX_LOADED_ROWS, keep, cx);
    }

    /// Restarts the rest period, after which the rows away from the reading position leave memory.
    /// They load again when scrolled back to. A running turn, however quiet, is not a rest.
    fn release_rows_when_idle(&mut self, cx: &mut Context<Self>) {
        self.last_used = cx.background_executor().now();
        if self.idle_release.is_some() {
            return;
        }
        self.idle_release = Some(cx.spawn(async move |this, cx| {
            let mut wait = IDLE_RELEASE;
            loop {
                cx.background_executor().timer(wait).await;
                let remaining = this.update(cx, |this, cx| {
                    let running = this
                        .run_descriptors
                        .iter()
                        .any(|descriptor| descriptor.state == Some(hull_core::RunState::Running));
                    if running || this.find.is_some() {
                        return Some(IDLE_RELEASE);
                    }
                    let rested = cx.background_executor().now() - this.last_used;
                    if rested < IDLE_RELEASE {
                        return Some(IDLE_RELEASE - rested);
                    }
                    this.idle_release = None;
                    this.settle_within(0, None, cx);
                    None
                });
                // The view may already be closed.
                let Ok(Some(remaining)) = remaining else {
                    return;
                };
                wait = remaining;
            }
        }));
    }

    /// The row being read. A chat that follows its latest message is read at its end: folded tool
    /// calls have no height, so its top visible row can be hundreds of rows above that.
    fn reading_row(&self) -> usize {
        if self.list.is_following_tail() {
            self.rows.len().saturating_sub(1)
        } else {
            self.list.logical_scroll_top().item_ix
        }
    }

    fn settle_within(&mut self, limit: usize, keep: Option<RunId>, cx: &mut Context<Self>) {
        if self.history_load_state != TranscriptHistoryLoadState::Loaded
            || self.scroll_motion.is_active()
            || self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.page_load_state.is_loading())
        {
            return;
        }
        if self.rows.len() > limit {
            let top = self.reading_row();
            let near = top.saturating_sub(NEARBY_ROWS)..top.saturating_add(NEARBY_ROWS);
            let mut far: Vec<_> = self
                .loaded_runs
                .iter()
                .filter(|loaded| {
                    let run = Some(loaded.metadata.run);
                    loaded.descriptor_index != 0 && run != self.run && run != keep
                })
                .filter_map(|loaded| {
                    let run = loaded.metadata.run;
                    let start = self.rows.iter().position(|row| row.run == run)?;
                    let end = self.rows.iter().rposition(|row| row.run == run)? + 1;
                    let distance = if end <= near.start {
                        near.start - end
                    } else if start >= near.end {
                        start - near.end
                    } else {
                        return None;
                    };
                    Some((distance, run))
                })
                .collect();
            far.sort_by_key(|(distance, _)| std::cmp::Reverse(*distance));
            let mut dropped = false;
            for (_, run) in far {
                if self.rows.len() <= limit {
                    break;
                }
                self.unload_run(run);
                dropped = true;
            }
            if dropped {
                self.rebuild_find(cx);
                cx.notify();
            }
            // A Find jump is walking pages to reach its match, so none may drop under it.
            if self.find.as_ref().is_none_or(|find| find.jump.is_none()) {
                self.drop_far_pages(limit, cx);
            }
        }
        if self.find.as_ref().is_some_and(|find| find.jump.is_some()) {
            return;
        }
        // Dropping shifts the rows above the reading position, so read it again.
        let top = self.reading_row();
        let reload = self.loaded_runs.iter().find_map(|loaded| {
            // A page of only hidden messages has no rows; the run's own rows stand in for it.
            let run = loaded.metadata.run;
            let first = self
                .page_rows(loaded, loaded.resident.start)
                .map(|rows| rows.start)
                .or_else(|| self.rows.iter().position(|row| row.run == run))?;
            let last = loaded
                .resident
                .end
                .checked_sub(1)
                .and_then(|page| self.page_rows(loaded, page))
                .map(|rows| rows.end)
                .or_else(|| Some(self.rows.iter().rposition(|row| row.run == run)? + 1))?;
            let earlier = loaded
                .earlier_page()
                .filter(|_| first.abs_diff(top) < NEARBY_ROWS);
            let later = (last.abs_diff(top) < NEARBY_ROWS)
                .then(|| loaded.next_page())
                .flatten();
            earlier
                .or(later.map(Some))
                .map(|cursor| (loaded.metadata.run, cursor))
        });
        if let Some((run, cursor)) = reload {
            self.load_run_page(run, cursor, cx);
            return;
        }
        let missing = self.loaded_runs.windows(2).find_map(|pair| {
            let [newer, older] = pair else {
                return None;
            };
            if older.descriptor_index >= self.run_descriptors.len()
                || older.descriptor_index <= newer.descriptor_index + 1
            {
                return None;
            }
            // The newer run's rows start where the older run's end.
            let boundary = self.row_end_for_run(older.metadata.run);
            (boundary.abs_diff(top) < NEARBY_ROWS).then(|| {
                if top < boundary {
                    older.descriptor_index - 1
                } else {
                    newer.descriptor_index + 1
                }
            })
        });
        if let Some(metadata) = missing.and_then(|index| self.run_descriptors.get(index).cloned()) {
            let run = metadata.run;
            self.insert_loaded_run(metadata, 0, cx);
            self.load_run_page(run, None, cx);
        }
    }

    pub(super) fn insert_loaded_run(
        &mut self,
        metadata: SeatTranscriptRun,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let run = metadata.run;
        if self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.metadata.run == run)
        {
            return;
        }
        let descriptor_index = self
            .run_descriptors
            .iter()
            .position(|descriptor| descriptor.run == run)
            .unwrap_or(index);
        let index = self
            .loaded_runs
            .iter()
            .position(|loaded| loaded.descriptor_index > descriptor_index)
            .unwrap_or(self.loaded_runs.len());
        self.loaded_runs
            .insert(index, LoadedTranscriptRun::new(metadata, descriptor_index));
        self.prepare_prompt_code_controls(run, cx);
        let insertion = self.row_insertion_for_run_index(index);
        let prompts = self.prompt_rows(run);
        let count = prompts.len();
        self.edit_rows(|rows| {
            rows.splice(insertion..insertion, prompts);
        });
        if count > 0 {
            self.list.splice(insertion..insertion, count);
        }
        self.recalculate_loaded_run_count();
        self.rebuild_find(cx);
        cx.notify();
    }

    /// Swaps the rows in `range` for `replacement`, telling the list only about rows that really
    /// change. Unchanged rows keep their measured height, a changed row keeps its place and the
    /// row being read keeps its screen position; only a row that comes or goes resets it.
    pub(super) fn replace_rows(&mut self, range: Range<usize>, replacement: Vec<TranscriptRow>) {
        let old = &self.rows[range.clone()];
        let prefix = old
            .iter()
            .zip(&replacement)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(replacement[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let (old_len, new_len) = (
            old.len() - prefix - suffix,
            replacement.len() - prefix - suffix,
        );
        let start = range.start + prefix;
        // Rows that keep their key but change are measured again where they are.
        let paired = old[prefix..prefix + old_len]
            .iter()
            .zip(&replacement[prefix..prefix + new_len])
            .take_while(|(a, b)| a.key() == b.key())
            .count();
        let old_last = self.rows.len().checked_sub(1);
        self.edit_rows(|rows| {
            rows.splice(range, replacement);
        });
        if paired > 0 {
            self.list.remeasure_items(start..start + paired);
        }
        if old_len > paired || new_len > paired {
            self.list
                .splice(start + paired..start + old_len, new_len - paired);
        }
        // The last row also carries the live reply, status and bottom rest, so a row that
        // gains or loses that place is measured again where it stands.
        let new_last = self.rows.len().checked_sub(1);
        if old_last != new_last {
            for index in old_last.into_iter().chain(new_last) {
                if index < self.rows.len() {
                    self.list.remeasure_items(index..index + 1);
                }
            }
        }
    }

    pub(super) fn reorder_run_rows(&mut self) {
        let order: HashMap<_, _> = self
            .loaded_runs
            .iter()
            .rev()
            .enumerate()
            .map(|(position, loaded)| (loaded.metadata.run, position))
            .collect();
        let mut ordered = self.rows.to_vec();
        ordered.retain(|row| order.contains_key(&row.run));
        ordered.sort_by_key(|row| order.get(&row.run).copied());
        self.replace_rows(0..self.rows.len(), ordered);
    }

    fn row_run_order(&self) -> Vec<RunId> {
        let mut order = Vec::new();
        for row in self.rows.iter() {
            if order.last() != Some(&row.run) {
                order.push(row.run);
            }
        }
        order
    }

    fn loaded_run_order(&self) -> Vec<RunId> {
        self.loaded_runs
            .iter()
            .rev()
            .filter(|loaded| self.rows.iter().any(|row| row.run == loaded.metadata.run))
            .map(|loaded| loaded.metadata.run)
            .collect()
    }

    fn row_insertion_for_run_index(&self, index: usize) -> usize {
        self.loaded_runs
            .iter()
            .take(index)
            .rev()
            .find_map(|loaded| {
                self.rows
                    .iter()
                    .position(|row| row.run == loaded.metadata.run)
            })
            .unwrap_or(self.rows.len())
    }

    fn prompt_rows(&self, run: RunId) -> Vec<TranscriptRow> {
        let Some(loaded) = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return Vec::new();
        };
        let mut rows = loaded.metadata.task.map_or_else(Vec::new, |task| {
            let started_at = loaded.metadata.started_at;
            loaded
                .metadata
                .user_messages
                .iter()
                .enumerate()
                .map(|(index, message)| TranscriptRow {
                    run,
                    kind: TranscriptRowKind::Prompt {
                        task,
                        index,
                        message: message.clone(),
                        started_at,
                        fresh_start: (index == 0)
                            .then(|| loaded.metadata.fresh_start.clone())
                            .flatten(),
                    },
                })
                .collect()
        });
        if matches!(
            loaded.metadata.state,
            Some(
                hull_core::RunState::Failed
                    | hull_core::RunState::Interrupted
                    | hull_core::RunState::Cancelled
            )
        ) {
            rows.push(TranscriptRow {
                run,
                kind: TranscriptRowKind::TerminalNotice,
            });
        }
        rows
    }

    fn replace_run_prompt_rows(&mut self, run: RunId, cx: &mut Context<Self>) {
        self.prepare_prompt_code_controls(run, cx);
        let start = self
            .rows
            .iter()
            .position(|row| row.run == run)
            .unwrap_or_else(|| {
                self.loaded_runs
                    .iter()
                    .position(|loaded| loaded.metadata.run == run)
                    .map_or(self.rows.len(), |index| {
                        self.row_insertion_for_run_index(index)
                    })
            });
        let old_count = self.rows.iter().filter(|row| row.run == run).count();
        let mut replacement = self.prompt_rows(run);
        let old_blocks = self
            .rows
            .iter()
            .filter(|row| {
                row.run == run
                    && matches!(row.kind, TranscriptRowKind::Block(_))
                    && !replacement.iter().any(|prompt| {
                        prompt.message().map(Message::id) == row.message().map(Message::id)
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        let notice =
            replacement.pop_if(|row| matches!(row.kind, TranscriptRowKind::TerminalNotice));
        replacement.extend(old_blocks);
        replacement.extend(notice);
        self.replace_rows(start..start + old_count, replacement);
        self.rebuild_find(cx);
        cx.notify();
    }

    fn prepare_prompt_code_controls(&mut self, run: RunId, cx: &mut Context<Self>) {
        let Some(loaded) = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return;
        };
        let Some(task) = loaded.metadata.task else {
            return;
        };
        let messages = loaded.metadata.user_messages.clone();
        for (index, message) in messages.iter().enumerate() {
            self.prepare_message_code_controls(
                TranscriptMessageKey::Prompt { run, task, index },
                message,
                cx,
            );
        }
    }

    pub(super) fn remove_run(&mut self, run: RunId) {
        self.unload_run(run);
        self.expanded_message_details.retain(|key| key.run() != run);
        self.expanded_relayed_messages
            .retain(|key| key.run() != run);
        self.expanded_tool_calls.retain(|(key, _)| key.run() != run);
        self.tool_details.retain(|(key, _), _| key.run() != run);
        self.expanded_tool_groups.retain(|key| key.run() != run);
        self.expanded_thinking.retain(|key| key.run() != run);
    }

    /// Drops a run's rows; what the user opened in it stays open when it loads again.
    fn unload_run(&mut self, run: RunId) {
        if let Some(start) = self.rows.iter().position(|row| row.run == run) {
            let end = self.rows.iter().rposition(|row| row.run == run);
            self.drop_rows(start..end.map_or(start, |end| end + 1));
        }
        self.loaded_runs.retain(|loaded| loaded.metadata.run != run);
        self.recalculate_loaded_run_count();
    }

    fn drop_rows(&mut self, range: std::ops::Range<usize>) {
        let dropped: HashSet<_> = self.rows[range.clone()]
            .iter()
            .map(TranscriptRow::key)
            .collect();
        self.edit_rows(|rows| {
            rows.drain(range.clone());
        });
        self.list.splice(range, 0);
        Rc::make_mut(&mut self.code_scroll_controls)
            .retain(|target, _| !dropped.contains(&target.message()));
    }

    /// The rows a page holds, which are next to each other. The page after one is told by where
    /// it starts, so a page needs no row count of its own.
    fn page_rows(
        &self,
        loaded: &LoadedTranscriptRun,
        page: usize,
    ) -> Option<std::ops::Range<usize>> {
        let after = loaded
            .pages
            .get(page)
            .copied()
            .flatten()
            .and_then(TranscriptCursor::after_sequence);
        let through = loaded
            .pages
            .get(page + 1)
            .copied()
            .flatten()
            .and_then(TranscriptCursor::after_sequence);
        let in_page = |row: &TranscriptRow| {
            row.run == loaded.metadata.run
                && matches!(&row.kind, TranscriptRowKind::Block(block)
                    if after.is_none_or(|after| block.sequence > after)
                        && through.is_none_or(|through| block.sequence <= through))
        };
        let start = self.rows.iter().position(in_page)?;
        let end = self.rows.iter().rposition(in_page)?;
        Some(start..end + 1)
    }

    /// While more than `limit` rows are loaded, drops a run's first or last page in memory when
    /// that page is the farthest from the reading position. Pages beside the reading position and
    /// the page holding the shown Find match stay, as does one page of every run.
    pub(super) fn drop_far_pages(&mut self, limit: usize, cx: &mut Context<Self>) -> bool {
        let mut dropped = false;
        while self.rows.len() > limit {
            let top = self.reading_row();
            let near = top.saturating_sub(NEARBY_ROWS)..top.saturating_add(NEARBY_ROWS);
            let shown = self.find.as_ref().and_then(|find| {
                let results = &find.results;
                results.matches.get(results.selected).map(|item| item.row)
            });
            let farthest = self
                .loaded_runs
                .iter()
                .filter(|loaded| loaded.resident.len() > 1)
                .flat_map(|loaded| {
                    let (first, last) = (loaded.resident.start, loaded.resident.end - 1);
                    [(loaded, first, true), (loaded, last, false)]
                })
                .filter_map(|(loaded, page, first)| {
                    // A page of only hidden messages has no rows. It sits at the edge of the nearest
                    // page inside it with rows, so one beside the reading position is not dropped
                    // and reloaded.
                    let rows = match self.page_rows(loaded, page) {
                        Some(rows) => rows,
                        None => {
                            let rows = |page| self.page_rows(loaded, page);
                            let inner = if first {
                                (page + 1..loaded.resident.end).find_map(rows)
                            } else {
                                (loaded.resident.start..page).rev().find_map(rows)
                            };
                            let Some(inner) = inner else {
                                return Some((usize::MAX, loaded.metadata.run, first, 0..0));
                            };
                            let edge = if first { inner.start } else { inner.end };
                            edge..edge
                        }
                    };
                    let distance = if rows.end <= near.start {
                        near.start - rows.end
                    } else if rows.start >= near.end {
                        rows.start - near.end
                    } else {
                        return None;
                    };
                    (!shown.is_some_and(|row| rows.contains(&row))).then_some((
                        distance,
                        loaded.metadata.run,
                        first,
                        rows,
                    ))
                })
                .max_by_key(|(distance, ..)| *distance);
            let Some((_, run, first, rows)) = farthest else {
                break;
            };
            self.drop_rows(rows);
            if let Some(loaded) = self
                .loaded_runs
                .iter_mut()
                .find(|loaded| loaded.metadata.run == run)
            {
                if first {
                    loaded.resident.start += 1;
                } else {
                    loaded.resident.end -= 1;
                }
            }
            dropped = true;
        }
        if dropped {
            self.rebuild_find(cx);
            cx.notify();
        }
        dropped
    }

    pub(super) fn request_older_run(&mut self, cx: &mut Context<Self>) {
        if !self.history_lookup_allowed
            || self.history_load_state != TranscriptHistoryLoadState::Loaded
            || self.error.is_some()
            || matches!(
                self.older_run_load_state,
                OlderRunLoadState::Loading(_) | OlderRunLoadState::Retry { .. }
            )
            || self.next_older_run_index >= self.run_descriptors.len()
        {
            return;
        }
        if self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.older_run_load_state = OlderRunLoadState::Pending;
            return;
        }
        let metadata = self.run_descriptors[self.next_older_run_index].clone();
        let run = metadata.run;
        // Set first: inserting rebuilds Find, which may request the next older run.
        self.older_run_load_state = OlderRunLoadState::Loading(run);
        self.older_run_slow = false;
        self.older_run_status = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OLDER_RUN_STATUS_DELAY).await;
            // The view may already be closed.
            this.update(cx, |this, cx| {
                this.older_run_slow = true;
                cx.notify();
            })
            .ok();
        }));
        self.insert_loaded_run(metadata, 0, cx);
        self.load_run_page(run, None, cx);
    }

    fn is_loading_older_run(&self, run: RunId) -> bool {
        self.older_run_load_state == OlderRunLoadState::Loading(run)
    }

    fn fail_page_load(
        &mut self,
        run: RunId,
        cursor: Option<TranscriptCursor>,
        error: &'static str,
    ) {
        let loading_next_page = cursor.is_some()
            || self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == run && loaded.resident.start > 0);
        if !loading_next_page
            && self.initial_history != InitialHistory::Loaded
            && self
                .run_descriptors
                .first()
                .is_some_and(|item| item.run == run)
        {
            self.initial_history = InitialHistory::Failed;
        }
        if self.is_loading_older_run(run) {
            self.remove_run(run);
            self.older_run_load_state = OlderRunLoadState::Retry { run, error };
        } else if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.page_load_state = if loading_next_page {
                TranscriptPageLoadState::FailedNextPage
            } else {
                TranscriptPageLoadState::NotLoaded
            };
        }
        self.error = Some(error);
        self.error_owner = Failure::default();
        self.failed_page = Some((run, cursor));
        // A refresh deferred behind this load won't run after an error, so its saved copy won't come.
        self.provisional_drop_armed = self
            .provisional_drop_requested
            .take()
            .or(self.provisional_drop_armed);
        self.drop_armed_provisional();
    }

    pub(super) fn load_run_page(
        &mut self,
        run: RunId,
        cursor: Option<TranscriptCursor>,
        cx: &mut Context<Self>,
    ) {
        let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return;
        };
        // Once the first page is loaded, a load from the start is only the page just above the
        // ones in memory. Any other would append the first page again after the last.
        if loaded.page_load_state.is_loading()
            || (loaded.page_load_state.first_page_loaded()
                && cursor.is_none()
                && loaded.resident.start != 1)
        {
            return;
        }
        let refreshing = matches!(loaded.page_load_state, TranscriptPageLoadState::NotLoaded)
            && loaded.reloads_last_page(cursor.and_then(TranscriptCursor::after_sequence));
        loaded.page_load_state = loaded.page_load_state.begin_loading();
        let target = self.target;
        let data = self.data.clone();
        self.error = None;
        self.failed_page = None;
        self.sync_error_toast(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = async {
                let cursor = if let Some(cursor) = cursor.filter(|_| refreshing) {
                    let (first, _) = data.load_transcript_page(target, run, None).await?;
                    let high_water = first
                        .high_water_sequence
                        .unwrap_or(cursor.high_water_sequence());
                    let updated = TranscriptCursor::new(
                        cursor.project(),
                        cursor.run(),
                        cursor.after_sequence(),
                        high_water,
                    );
                    Some(if let Some(fragment) = cursor.fragment() {
                        updated.with_fragment(fragment)
                    } else {
                        updated
                    })
                } else {
                    cursor
                };
                data.load_transcript_page(target, run, cursor)
                    .await
                    .map(|(page, activity)| (cursor, page, activity))
            }
            .await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                this.load_tasks.remove(&Some(run));
                match result {
                    Ok((requested_cursor, page, activity)) => {
                        if let Some(loaded) = this
                            .loaded_runs
                            .iter_mut()
                            .find(|loaded| loaded.metadata.run == run)
                        {
                            loaded.shell_activity = activity;
                        }
                        if let Err(error) =
                            this.accept_content_page(run, requested_cursor, page, cx)
                        {
                            this.fail_page_load(run, cursor, error);
                        }
                        if this.is_loading_older_run(run) {
                            this.older_run_load_state = OlderRunLoadState::Idle;
                            this.recalculate_loaded_run_count();
                        }
                        if this.error.is_none() {
                            this.reveal_pending_prompt(cx);
                        }
                    }
                    Err(error) => this.fail_page_load(run, cursor, transcript_error_copy(&error)),
                }
                if this.older_run_load_state == OlderRunLoadState::Pending {
                    this.older_run_load_state = OlderRunLoadState::Idle;
                    if this.error.is_none() {
                        this.request_older_run(cx);
                    }
                }
                if this.error.is_none()
                    && (!this.pending_run_refreshes.is_empty() || this.history_reload_pending)
                    && !this
                        .loaded_runs
                        .iter()
                        .any(|loaded| loaded.page_load_state.is_loading())
                {
                    this.history_reload_pending = false;
                    this.load_history(cx);
                }
                this.restore_older_retry();
                this.sync_error_toast(cx);
                this.rebuild_find(cx);
                if this.error.is_none() {
                    this.settle_working_set(Some(run), cx);
                    let fragment = this
                        .loaded_runs
                        .iter()
                        .find(|loaded| loaded.metadata.run == run)
                        .and_then(|loaded| loaded.fragment_cursor);
                    if this.follow_tail_run == Some(run) {
                        this.advance_tail(run, cx);
                    } else if fragment.is_some() {
                        // A message arrives in parts; fetch the rest without waiting on a scroll.
                        this.load_run_page(run, fragment, cx);
                    } else {
                        this.load_more_at_end(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.load_tasks.insert(Some(run), task);
        self.rebuild_find(cx);
        cx.notify();
    }

    pub(crate) fn refresh_shell_activity(&mut self, cx: &mut Context<Self>) {
        if self.loaded_runs.iter().any(|loaded| {
            !loaded.shell_activity.running.is_empty() || loaded.page_load_state.is_loading()
        }) {
            self.refresh_from_durable_event(cx);
        }
    }

    pub(crate) fn refresh_from_durable_event(&mut self, cx: &mut Context<Self>) {
        for loaded in &self.loaded_runs {
            if (!loaded.shell_activity.running.is_empty() || loaded.page_load_state.is_loading())
                && !self.pending_run_refreshes.contains(&loaded.metadata.run)
            {
                self.pending_run_refreshes.push(loaded.metadata.run);
            }
        }
        if let Some(run) = self.run {
            self.queue_run_refresh(run);
        }
        if self.history_load_state == TranscriptHistoryLoadState::Loading {
            self.history_reload_pending = true;
        } else if !self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.load_history(cx);
        }
        self.rebuild_find(cx);
        cx.notify();
    }

    /// Refreshes after `run` changed. Its stream may belong to another observer, such as
    /// `hull seat send`, so it need not be the run this view follows.
    pub(crate) fn refresh_changed_run(&mut self, run: RunId, cx: &mut Context<Self>) {
        self.queue_run_refresh(run);
        self.refresh_from_durable_event(cx);
    }

    fn queue_run_refresh(&mut self, run: RunId) {
        if !self.pending_run_refreshes.contains(&run) {
            self.pending_run_refreshes.push(run);
        }
    }

    pub(super) fn advance_tail(&mut self, run: RunId, cx: &mut Context<Self>) {
        if !self.list.is_following_tail() {
            self.follow_tail_run = None;
            return;
        }
        self.follow_tail_run = Some(run);
        if self.history_load_state == TranscriptHistoryLoadState::Loading
            || self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.page_load_state.is_loading())
        {
            return;
        }
        if let Some(cursor) = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
            .and_then(LoadedTranscriptRun::next_page)
        {
            self.load_run_page(run, Some(cursor), cx);
        } else {
            self.follow_tail_run = None;
        }
    }

    pub(super) fn refresh_run_content(&mut self, run: RunId, cx: &mut Context<Self>) {
        if self.list.is_following_tail() {
            self.follow_tail_run = Some(run);
        }
        if self.history_load_state == TranscriptHistoryLoadState::Loading
            || self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.queue_run_refresh(run);
            return;
        }
        self.provisional_drop_armed = std::mem::take(&mut self.provisional_drop_requested);
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.fragment_cursor = None;
            loaded.fragment_assembly = None;
            loaded.page_load_state = TranscriptPageLoadState::NotLoaded;
        } else if let Some(metadata) = self
            .run_descriptors
            .iter()
            .find(|item| item.run == run)
            .cloned()
        {
            self.insert_loaded_run(metadata, self.loaded_runs.len(), cx);
        }
        self.error = None;
        if !self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.metadata.run == run)
        {
            // No saved copy will load for this run, so nothing replaces the live reply.
            self.drop_armed_provisional();
        }
        // New saved messages land in the last page in memory, so only that page loads again.
        let last_page = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
            .and_then(LoadedTranscriptRun::last_page_start)
            .flatten();
        self.load_run_page(run, last_page, cx);
    }

    fn drop_armed_provisional(&mut self) {
        if self.provisional_drop_armed.take() == Some(self.provisional_sequence) {
            self.provisional_text.clear();
            self.reset_live_image_tracking();
            self.provisional_reasoning.clear();
            self.remeasure_provisional_row();
        }
    }

    /// A chat read at its newest rows loads the page after them, so its latest messages
    /// always arrive without a button.
    /// Only the run that ends the chat pages on, and not while the run list reloads: that reload
    /// queues the newest rows itself.
    pub(super) fn load_more_at_end(&mut self, cx: &mut Context<Self>) {
        let last = self.rows.last().map(|row| row.run);
        // A chat with no rows yet is still assembling its first message.
        let Some(run) = last.or_else(|| self.pageable_run().map(|loaded| loaded.metadata.run))
        else {
            return;
        };
        let next = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run && !loaded.page_load_state.is_loading())
            .and_then(LoadedTranscriptRun::next_page);
        if next.is_some()
            && self.error.is_none()
            && !self.load_tasks.contains_key(&None)
            && (self.list.is_following_tail() || self.list.is_scrolled_to_end() == Some(true))
        {
            self.load_run_page(run, next, cx);
        }
    }

    pub(super) fn load_next_reveal_page(&mut self, cx: &mut Context<Self>) {
        let page = self.pageable_run().and_then(|loaded| {
            loaded
                .next_page()
                .map(|cursor| (loaded.metadata.run, cursor))
        });
        if let Some((run, cursor)) = page {
            self.load_run_page(run, Some(cursor), cx);
        } else if self.history_load_state == TranscriptHistoryLoadState::Loaded {
            self.request_older_run(cx);
        } else {
            self.load_history(cx);
        }
    }

    pub(super) fn retry_load(&mut self, cx: &mut Context<Self>) {
        if self.history_load_state != TranscriptHistoryLoadState::Loaded {
            self.load_history(cx);
        } else if let OlderRunLoadState::Retry { run, .. } = self.older_run_load_state
            && self.failed_page == Some((run, None))
        {
            if self.history_lookup_allowed
                && self
                    .run_descriptors
                    .get(self.next_older_run_index)
                    .is_some_and(|item| item.run == run)
                && !self
                    .loaded_runs
                    .iter()
                    .any(|run| run.page_load_state.is_loading())
            {
                self.older_run_load_state = OlderRunLoadState::Idle;
                self.error = None;
                self.request_older_run(cx);
            }
        } else if let Some((run, cursor)) = self.failed_page {
            self.load_run_page(run, cursor, cx);
        }
    }

    fn accept_page(
        &mut self,
        requested_run: RunId,
        page: TranscriptPage,
        after: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        if page.project != self.target.project || page.run != requested_run {
            return false;
        }
        let run = page.run;
        let Some(loaded) = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return false;
        };
        let next_cursor = page.next_cursor;
        let earlier = loaded.is_earlier_page(after);
        // A page that starts where the last page in memory starts is that page again, saved with more.
        let reload = loaded.reloads_last_page(after);
        let reloaded_rows = reload
            .then(|| self.page_rows(loaded, loaded.resident.end - 1))
            .flatten();
        let blocks: Vec<_> = page
            .blocks
            .into_iter()
            .filter(|block| {
                // Admission persists the wake input first. Later corrections are real user messages.
                !(block.sequence == 1
                    && loaded.metadata.shell_completion_source.is_some()
                    && block.message.role() == Role::User)
                    && (block.message.role() != Role::System
                    || block.message.covered_up_to().is_some()
                    || block.message.diagnostic().is_some())
                    // The command's own row shows what it returned.
                    && !block.message.is_command_result()
                    // A committed copy can repeat the task prompt; keep its existing row and key.
                    && !loaded.metadata.user_messages.iter().any(|prompt| prompt.id() == block.message.id())
            })
            .collect();
        self.prepare_code_scroll_controls(run, &blocks, cx);
        let rows = blocks
            .into_iter()
            .map(|block| TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(block),
            })
            .collect::<Vec<_>>();
        let first_block = self
            .rows
            .iter()
            .position(|row| row.run == run && matches!(row.kind, TranscriptRowKind::Block(_)));
        let range = if let Some(rows) = reloaded_rows {
            rows
        } else if earlier {
            let start = first_block.unwrap_or_else(|| self.block_end_for_run(run));
            start..start
        } else {
            self.block_end_for_run(run)..self.block_end_for_run(run)
        };
        self.replace_rows(range, rows);
        self.drop_armed_provisional();
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            if earlier {
                loaded.resident.start -= 1;
            } else if reload {
                if loaded.resident.end == loaded.pages.len() {
                    loaded.next_cursor = next_cursor;
                }
            } else if loaded.pages.is_empty() {
                loaded.pages = vec![None];
                loaded.resident = 0..1;
                loaded.next_cursor = next_cursor;
            } else {
                if loaded.resident.end == loaded.pages.len() {
                    loaded.pages.push(loaded.next_cursor);
                    loaded.next_cursor = next_cursor;
                }
                loaded.resident.end += 1;
            }
            loaded.page_load_state = TranscriptPageLoadState::Loaded;
        }
        self.watch_live_shell(cx);
        self.prepare_question_answers(cx);
        true
    }

    fn row_end_for_run(&self, run: RunId) -> usize {
        self.rows
            .iter()
            .rposition(|row| row.run == run)
            .map_or_else(
                || {
                    self.loaded_runs
                        .iter()
                        .position(|loaded| loaded.metadata.run == run)
                        .map_or(self.rows.len(), |index| {
                            self.row_insertion_for_run_index(index)
                        })
                },
                |index| index + 1,
            )
    }

    fn block_end_for_run(&self, run: RunId) -> usize {
        let end = self.row_end_for_run(run);
        if end > 0
            && self.rows.get(end - 1).is_some_and(|row| {
                row.run == run && matches!(row.kind, TranscriptRowKind::TerminalNotice)
            })
        {
            end - 1
        } else {
            end
        }
    }

    fn pageable_run(&self) -> Option<&LoadedTranscriptRun> {
        self.loaded_runs
            .iter()
            .find(|loaded| loaded.page_load_state.is_loading())
            .or_else(|| {
                self.loaded_runs.iter().find(|loaded| {
                    loaded.page_load_state == TranscriptPageLoadState::FailedNextPage
                })
            })
            .or_else(|| {
                self.run.and_then(|run| {
                    self.loaded_runs
                        .iter()
                        .find(|loaded| loaded.metadata.run == run && loaded.next_page().is_some())
                })
            })
            .or_else(|| {
                self.loaded_runs
                    .iter()
                    .find(|loaded| loaded.next_page().is_some())
            })
    }

    pub(super) fn current_page_state(&self) -> TranscriptPageLoadState {
        self.pageable_run()
            .map_or(TranscriptPageLoadState::NotLoaded, |loaded| {
                loaded.page_load_state
            })
    }

    pub(super) fn follow_latest(&mut self, cx: &mut Context<Self>) {
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.follow_latest(self, cx);
        self.rebuild_find(cx);
        cx.notify();
    }

    pub(super) fn page_label(&self) -> Option<String> {
        if let Some((loaded, total)) = self.fragment_progress() {
            return Some(format!("Loading message {}%", loaded * 100 / total));
        }
        if self.run_waiting() || self.tool_activity_active() {
            return None;
        }
        if self.older_run_slow && matches!(self.older_run_load_state, OlderRunLoadState::Loading(_))
        {
            return Some("Loading older transcript".to_owned());
        }
        if self.current_page_state().is_loading() && self.rows.is_empty() {
            return Some("Loading transcript".to_owned());
        }
        None
    }
}
