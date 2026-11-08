use super::*;

impl TranscriptView {
    pub(crate) fn reload_history(&mut self, cx: &mut Context<Self>) {
        if self.history_load_state == TranscriptHistoryLoadState::Loading {
            self.history_reload_pending = true;
            return;
        }
        self.load_history(cx);
    }

    pub(super) fn load_history(&mut self, cx: &mut Context<Self>) {
        if !self.history_lookup_allowed
            || self.history_load_state == TranscriptHistoryLoadState::Loading
        {
            return;
        }
        let target = self.target;
        let request_generation = self.request_generation;
        let data = self.data.clone();
        self.history_load_state = TranscriptHistoryLoadState::Loading;
        self.error = None;
        self.start_slow_load_timer(cx);
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let (descriptors, clear_boundaries) = tokio::try_join!(
                    data.load_seat_transcript_runs(target.seat),
                    data.load_seat_transcript_clear_boundaries(target.seat),
                )?;
                Ok((descriptors, clear_boundaries))
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.request_generation != request_generation {
                    return;
                }
                this.load_task = None;
                match result {
                    Ok((descriptors, clear_boundaries)) => {
                        this.clear_boundaries = clear_boundaries;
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
                            if !this
                                .loaded_runs
                                .iter()
                                .any(|loaded| loaded.metadata.run == run)
                                && let Some(metadata) = this
                                    .run_descriptors
                                    .iter()
                                    .find(|item| item.run == run)
                                    .cloned()
                            {
                                let index = this.loaded_runs.len();
                                this.insert_loaded_run(metadata, index, cx);
                            }
                            this.load_run_page(run, None, cx);
                        }
                        this.history_load_state = TranscriptHistoryLoadState::Loaded;
                        this.clear_slow_load_if_idle();
                        if let Some(run) = this.pending_run_refresh.take() {
                            let page_is_loading = this
                                .loaded_runs
                                .iter()
                                .find(|loaded| loaded.metadata.run == run)
                                .is_some_and(|loaded| loaded.page_load_state.is_loading());
                            if !page_is_loading {
                                this.refresh_run_content(run, cx);
                            }
                        }
                    }
                    Err(error) => {
                        this.error = Some(transcript_error_copy(&error));
                        this.history_load_state = TranscriptHistoryLoadState::NotLoaded;
                        this.clear_slow_load();
                    }
                }
                if std::mem::take(&mut this.history_reload_pending) {
                    this.load_history(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply_run_descriptors(
        &mut self,
        mut descriptors: Vec<SeatTranscriptRun>,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn recalculate_loaded_run_count(&mut self) {
        self.next_older_run_index = self
            .run_descriptors
            .iter()
            .take_while(|descriptor| {
                self.loaded_runs
                    .iter()
                    .any(|loaded| loaded.metadata.run == descriptor.run)
            })
            .count();
    }

    fn insert_loaded_run(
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
        self.loaded_runs.insert(
            index,
            LoadedTranscriptRun {
                metadata,
                descriptor_index,
                next_cursor: None,
                page_load_state: TranscriptPageLoadState::NotLoaded,
            },
        );
        self.prepare_prompt_code_controls(run, cx);
        let insertion = self.row_insertion_for_run_index(index);
        let prompts = self.prompt_rows(run);
        let count = prompts.len();
        self.rows.splice(insertion..insertion, prompts);
        if count > 0 {
            self.list.splice(insertion..insertion, count);
        }
        self.recalculate_loaded_run_count();
        cx.notify();
    }

    pub(super) fn reorder_run_rows(&mut self) {
        let mut rows = Vec::with_capacity(self.rows.len());
        for loaded in &self.loaded_runs {
            rows.extend(
                self.rows
                    .iter()
                    .filter(|row| row.run == loaded.metadata.run)
                    .cloned(),
            );
        }
        let old_count = self.rows.len();
        let new_count = rows.len();
        self.rows = rows;
        self.list.splice(0..old_count, new_count);
    }

    fn row_run_order(&self) -> Vec<RunId> {
        let mut order = Vec::new();
        for row in &self.rows {
            if order.last() != Some(&row.run) {
                order.push(row.run);
            }
        }
        order
    }

    fn loaded_run_order(&self) -> Vec<RunId> {
        self.loaded_runs
            .iter()
            .filter(|loaded| self.rows.iter().any(|row| row.run == loaded.metadata.run))
            .map(|loaded| loaded.metadata.run)
            .collect()
    }

    fn row_insertion_for_run_index(&self, index: usize) -> usize {
        self.loaded_runs
            .iter()
            .skip(index + 1)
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
        loaded
            .metadata
            .user_messages
            .iter()
            .enumerate()
            .map(|(index, message)| TranscriptRow {
                run,
                kind: TranscriptRowKind::Prompt {
                    task: loaded.metadata.task,
                    index,
                    message: message.clone(),
                },
            })
            .collect()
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
        let old_blocks = self
            .rows
            .iter()
            .filter(|row| row.run == run && matches!(row.kind, TranscriptRowKind::Block(_)))
            .cloned()
            .collect::<Vec<_>>();
        let mut replacement = self.prompt_rows(run);
        replacement.extend(old_blocks);
        let new_count = replacement.len();
        self.rows.retain(|row| row.run != run);
        self.rows.splice(start..start, replacement);
        self.list.splice(start..start + old_count, new_count);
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
        let task = loaded.metadata.task;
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
        let start = self.rows.iter().position(|row| row.run == run);
        let old_count = self.rows.iter().filter(|row| row.run == run).count();
        if let Some(start) = start {
            self.rows.retain(|row| row.run != run);
            self.list.splice(start..start + old_count, 0);
        }
        self.loaded_runs.retain(|loaded| loaded.metadata.run != run);
        self.code_scroll_controls
            .retain(|target, _| target.run() != run);
        self.summary_scroll_controls
            .retain(|key, _| key.run() != run);
        self.expanded_message_details.retain(|key| key.run() != run);
        self.expanded_tool_calls.retain(|(key, _)| key.run() != run);
        self.recalculate_loaded_run_count();
    }

    pub(super) fn request_older_run(&mut self, cx: &mut Context<Self>) {
        if !self.history_lookup_allowed
            || self.history_load_state != TranscriptHistoryLoadState::Loaded
            || matches!(self.older_run_load_state, OlderRunLoadState::Loading(_))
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
        self.insert_loaded_run(metadata, 0, cx);
        self.older_run_load_state = OlderRunLoadState::Loading(run);
        self.load_run_page(run, None, cx);
    }

    fn is_loading_older_run(&self, run: RunId) -> bool {
        self.older_run_load_state == OlderRunLoadState::Loading(run)
    }

    fn load_run_page(
        &mut self,
        run: RunId,
        cursor: Option<TranscriptCursor>,
        cx: &mut Context<Self>,
    ) {
        let starts_initial_page =
            cursor.is_none() && self.rows.is_empty() && self.provisional_text.is_empty();
        let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        else {
            return;
        };
        if loaded.page_load_state.is_loading()
            || (loaded.page_load_state.first_page_loaded() && cursor.is_none())
        {
            return;
        }
        let loading_next_page = cursor.is_some();
        loaded.page_load_state = loaded.page_load_state.begin_loading();
        let target = self.target;
        let request_generation = self.request_generation;
        let data = self.data.clone();
        self.error = None;
        if starts_initial_page {
            self.start_slow_load_timer(cx);
        }
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_transcript_content_page(run, cursor).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.request_generation != request_generation {
                    return;
                }
                this.load_task = None;
                match result {
                    Ok(page) => {
                        if !this.accept_page(run, page, cx) {
                            this.error =
                                Some("This transcript page no longer matches the selected seat.");
                            if this.is_loading_older_run(run) {
                                this.remove_run(run);
                                this.older_run_load_state = OlderRunLoadState::Retry;
                            } else if let Some(loaded) = this
                                .loaded_runs
                                .iter_mut()
                                .find(|loaded| loaded.metadata.run == run)
                            {
                                loaded.page_load_state = if loading_next_page {
                                    TranscriptPageLoadState::Loaded
                                } else {
                                    TranscriptPageLoadState::NotLoaded
                                };
                            }
                        }
                        if this.is_loading_older_run(run) {
                            this.older_run_load_state = OlderRunLoadState::Idle;
                            this.recalculate_loaded_run_count();
                        }
                    }
                    Err(error) => {
                        if this.is_loading_older_run(run) {
                            this.remove_run(run);
                            this.older_run_load_state = OlderRunLoadState::Retry;
                        } else if let Some(loaded) = this
                            .loaded_runs
                            .iter_mut()
                            .find(|loaded| loaded.metadata.run == run)
                        {
                            loaded.page_load_state = if loading_next_page {
                                TranscriptPageLoadState::Loaded
                            } else {
                                TranscriptPageLoadState::NotLoaded
                            };
                        }
                        this.error = Some(transcript_error_copy(&error));
                    }
                }
                this.clear_slow_load_if_idle();
                if this.older_run_load_state == OlderRunLoadState::Pending {
                    this.older_run_load_state = OlderRunLoadState::Idle;
                    this.request_older_run(cx);
                }
                if this.pending_run_refresh.is_some()
                    && !this
                        .loaded_runs
                        .iter()
                        .any(|loaded| loaded.page_load_state.is_loading())
                {
                    this.load_history(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn refresh_from_durable_event(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.run {
            self.pending_run_refresh = Some(run);
        }
        if !self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.load_history(cx);
        } else if self.history_load_state == TranscriptHistoryLoadState::Loading {
            self.history_reload_pending = true;
        }
        cx.notify();
    }

    pub(super) fn refresh_run_content(&mut self, run: RunId, cx: &mut Context<Self>) {
        if self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.page_load_state.is_loading())
        {
            self.pending_run_refresh = Some(run);
            return;
        }
        let mut start = None;
        let mut end = None;
        for (index, row) in self.rows.iter().enumerate() {
            if row.run == run && matches!(row.kind, TranscriptRowKind::Block(_)) {
                start.get_or_insert(index);
                end = Some(index + 1);
            }
        }
        if let (Some(start), Some(end)) = (start, end) {
            self.rows.drain(start..end);
            self.list.splice(start..end, 0);
        }
        self.code_scroll_controls
            .retain(|target, _| target.run() != run);
        self.summary_scroll_controls
            .retain(|key, _| key.run() != run);
        self.expanded_message_details.retain(|key| key.run() != run);
        self.expanded_tool_calls.retain(|(key, _)| key.run() != run);
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.next_cursor = None;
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
        self.load_run_page(run, None, cx);
    }

    pub(super) fn load_next_page(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = self.pageable_run() else {
            self.load_history(cx);
            return;
        };
        let run = loaded.metadata.run;
        let cursor = loaded.next_cursor;
        if cursor.is_some() {
            self.load_run_page(run, cursor, cx);
        }
    }

    pub(super) fn retry_load(&mut self, cx: &mut Context<Self>) {
        if self.initial_load_is_active() {
            self.request_generation = self.request_generation.wrapping_add(1);
            self.load_task = None;
            self.history_load_state = TranscriptHistoryLoadState::NotLoaded;
            for loaded in &mut self.loaded_runs {
                if loaded.page_load_state == TranscriptPageLoadState::LoadingFirstPage {
                    loaded.page_load_state = TranscriptPageLoadState::NotLoaded;
                }
            }
            self.clear_slow_load();
            self.error = None;
            self.load_history(cx);
        } else if self.older_run_load_state == OlderRunLoadState::Retry {
            self.older_run_load_state = OlderRunLoadState::Idle;
            self.request_older_run(cx);
        } else if self.history_load_state != TranscriptHistoryLoadState::Loaded {
            self.load_history(cx);
        } else {
            self.load_next_page(cx);
        }
    }

    pub(super) fn initial_load_is_active(&self) -> bool {
        self.rows.is_empty()
            && self.provisional_text.is_empty()
            && (self.history_load_state == TranscriptHistoryLoadState::Loading
                || self.current_page_state() == TranscriptPageLoadState::LoadingFirstPage)
    }

    fn start_slow_load_timer(&mut self, cx: &mut Context<Self>) {
        if !self.rows.is_empty()
            || !self.provisional_text.is_empty()
            || self.slow_load_task.is_some()
        {
            return;
        }
        let generation = self.request_generation;
        self.slow_load_state = SlowLoadState::Hidden;
        self.slow_load_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.request_generation == generation && this.initial_load_is_active() {
                    this.slow_load_state = SlowLoadState::Visible;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn clear_slow_load(&mut self) {
        self.slow_load_task.take();
        self.slow_load_state = SlowLoadState::Hidden;
    }

    fn clear_slow_load_if_idle(&mut self) {
        if !self.initial_load_is_active() {
            self.clear_slow_load();
        }
    }

    fn accept_page(
        &mut self,
        requested_run: RunId,
        page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> bool {
        if page.project != self.target.project
            || page.run != requested_run
            || !self
                .loaded_runs
                .iter()
                .any(|loaded| loaded.metadata.run == page.run)
        {
            return false;
        }
        let run = page.run;
        let next_cursor = page.next_cursor;
        let blocks = transcript_blocks_without_repeated_hook_configuration_diagnostics(
            run,
            &self.rows,
            page.blocks,
        );
        let count = blocks.len();
        self.prepare_code_scroll_controls(run, &blocks, cx);
        let rows = blocks
            .into_iter()
            .map(|block| TranscriptRow {
                run,
                kind: TranscriptRowKind::Block(block),
            })
            .collect::<Vec<_>>();
        let start = self.row_end_for_run(run);
        self.rows.splice(start..start, rows);
        if count > 0 {
            self.list.splice(start..start, count);
        }
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.next_cursor = next_cursor;
            loaded.page_load_state = TranscriptPageLoadState::Loaded;
        }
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

    fn pageable_run(&self) -> Option<&LoadedTranscriptRun> {
        self.loaded_runs
            .iter()
            .find(|loaded| loaded.page_load_state.is_loading())
            .or_else(|| {
                self.run.and_then(|run| {
                    self.loaded_runs
                        .iter()
                        .find(|loaded| loaded.metadata.run == run && loaded.next_cursor.is_some())
                })
            })
            .or_else(|| {
                self.loaded_runs
                    .iter()
                    .find(|loaded| loaded.next_cursor.is_some())
            })
    }

    pub(super) fn current_page_state(&self) -> TranscriptPageLoadState {
        self.pageable_run()
            .map_or(TranscriptPageLoadState::NotLoaded, |loaded| {
                loaded.page_load_state
            })
    }

    pub(super) fn current_cursor(&self) -> Option<TranscriptCursor> {
        self.pageable_run().and_then(|loaded| loaded.next_cursor)
    }

    pub(super) fn follow_latest(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to_end();
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    pub(super) fn page_label(&self) -> Option<String> {
        if self.run_waiting() || self.tool_activity_active() {
            return None;
        }
        if matches!(self.older_run_load_state, OlderRunLoadState::Loading(_)) {
            return Some("Loading older transcript".to_owned());
        }
        if self.current_page_state().is_loading() && self.rows.is_empty() {
            return Some("Loading transcript".to_owned());
        }
        if self.rows.is_empty() {
            return None;
        }
        transcript_truncation_notice(self.current_cursor().is_some()).map(str::to_owned)
    }
}
