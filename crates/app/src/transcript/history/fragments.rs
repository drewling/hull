use super::*;

impl TranscriptView {
    pub(super) fn accept_content_page(
        &mut self,
        requested_run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        mut page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        const INVALID: &str = "This transcript message is incomplete or invalid and remains hidden. Retry to reload it.";
        const MISMATCH: &str = "This transcript page no longer matches the selected seat.";
        if page.fragment.is_none() {
            let has_assembly = self.loaded_runs.iter().any(|loaded| {
                loaded.metadata.run == requested_run && loaded.fragment_assembly.is_some()
            });
            if has_assembly
                || requested_cursor.is_some_and(|cursor| cursor.fragment().is_some())
                || page
                    .next_cursor
                    .is_some_and(|cursor| cursor.fragment().is_some())
            {
                return Err(INVALID);
            }
            return self
                .accept_page(requested_run, page, cx)
                .then_some(())
                .ok_or(MISMATCH);
        }
        let loaded_index = self
            .loaded_runs
            .iter()
            .position(|loaded| loaded.metadata.run == requested_run);
        let existing = loaded_index.and_then(|index| {
            self.loaded_runs
                .get_mut(index)
                .and_then(|loaded| loaded.fragment_assembly.take())
        });
        let had_existing = existing.is_some();
        let mut assembly = match existing {
            Some(assembly) => assembly,
            None => {
                TranscriptFragmentAssembly::new(self.target, requested_run, requested_cursor, &page)
                    .ok_or(INVALID)?
            }
        };
        let previous_offset = assembly.progress().0;
        let Some(final_fragment) = assembly.append(&mut page) else {
            if had_existing
                && let Some(index) = loaded_index
                && let Some(loaded) = self.loaded_runs.get_mut(index)
            {
                loaded.fragment_assembly = Some(assembly);
            }
            return Err(INVALID);
        };
        if final_fragment {
            let Some(completed_page) = assembly.finish(page.next_cursor) else {
                assembly.rollback_to(previous_offset);
                if had_existing
                    && let Some(index) = loaded_index
                    && let Some(loaded) = self.loaded_runs.get_mut(index)
                {
                    loaded.fragment_assembly = Some(assembly);
                }
                return Err(INVALID);
            };
            if !self.accept_page(requested_run, completed_page, cx) {
                assembly.rollback_to(previous_offset);
                if had_existing
                    && let Some(index) = loaded_index
                    && let Some(loaded) = self.loaded_runs.get_mut(index)
                {
                    loaded.fragment_assembly = Some(assembly);
                }
                return Err(MISMATCH);
            }
            if let Some(index) = loaded_index
                && let Some(loaded) = self.loaded_runs.get_mut(index)
            {
                loaded.fragment_cursor = None;
                loaded.fragment_assembly = None;
            }
            return Ok(());
        }
        let cursor = page.next_cursor.ok_or(INVALID)?;
        let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == requested_run)
        else {
            return Err(MISMATCH);
        };
        loaded.fragment_cursor = Some(cursor);
        loaded.fragment_assembly = Some(assembly);
        loaded.page_load_state = TranscriptPageLoadState::Loaded;
        Ok(())
    }

    pub(in crate::transcript) fn fragment_progress(&self) -> Option<(u64, u64)> {
        self.pageable_run()
            .and_then(|loaded| loaded.fragment_assembly.as_ref())
            .map(TranscriptFragmentAssembly::progress)
    }
}
