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
        let existing = self
            .loaded_runs
            .iter()
            .find(|loaded| loaded.metadata.run == requested_run)
            .and_then(|loaded| loaded.fragment_assembly.clone());
        let mut assembly = match existing {
            Some(assembly) => assembly,
            None => {
                TranscriptFragmentAssembly::new(self.target, requested_run, requested_cursor, &page)
                    .ok_or(INVALID)?
            }
        };
        let final_fragment = assembly.append(&mut page).ok_or(INVALID)?;
        if final_fragment {
            return self.accept_completed_fragment(
                requested_run,
                assembly.finish(page.next_cursor).ok_or(INVALID)?,
                cx,
            );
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

    fn accept_completed_fragment(
        &mut self,
        run: RunId,
        page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !self.accept_page(run, page, cx) {
            return Err("This transcript page no longer matches the selected seat.");
        }
        if let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        {
            loaded.fragment_cursor = None;
            loaded.fragment_assembly = None;
        }
        Ok(())
    }

    pub(in crate::transcript) fn fragment_progress(&self) -> Option<(u64, u64)> {
        self.pageable_run()
            .and_then(|loaded| loaded.fragment_assembly.as_ref())
            .map(TranscriptFragmentAssembly::progress)
    }
}
