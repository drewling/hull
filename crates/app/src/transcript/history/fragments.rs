use super::*;

const INVALID: &str =
    "This transcript message is incomplete or invalid and remains hidden. Retry to reload it.";
const MISMATCH: &str = "This transcript page no longer matches the selected seat.";

impl TranscriptView {
    pub(super) fn accept_content_page(
        &mut self,
        requested_run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if page.fragment.is_some() {
            self.accept_fragment_page(requested_run, requested_cursor, page, cx)
        } else {
            self.accept_unfragmented_page(requested_run, requested_cursor, page, cx)
        }
    }

    fn accept_unfragmented_page(
        &mut self,
        run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let has_assembly = self
            .loaded_runs
            .iter()
            .any(|loaded| loaded.metadata.run == run && loaded.fragment_assembly.is_some());
        if has_assembly
            || requested_cursor.is_some_and(|cursor| cursor.fragment().is_some())
            || page
                .next_cursor
                .is_some_and(|cursor| cursor.fragment().is_some())
        {
            return Err(INVALID);
        }
        self.accept_page(run, page, cx)
            .then_some(())
            .ok_or(MISMATCH)
    }

    fn accept_fragment_page(
        &mut self,
        run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        mut page: TranscriptContentPage,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let loaded_index = self
            .loaded_runs
            .iter()
            .position(|loaded| loaded.metadata.run == run);
        let existing = loaded_index.and_then(|index| {
            self.loaded_runs
                .get_mut(index)
                .and_then(|loaded| loaded.fragment_assembly.take())
        });
        let (mut assembly, retained) = match existing {
            Some(assembly) => {
                let retained = loaded_index.map(|index| (index, assembly.progress().0));
                (assembly, retained)
            }
            None => (
                TranscriptFragmentAssembly::new(self.target, run, requested_cursor, &page)
                    .ok_or(INVALID)?,
                None,
            ),
        };
        let Some(final_fragment) = assembly.append(&mut page) else {
            self.restore_fragment_assembly(retained, assembly);
            return Err(INVALID);
        };
        if final_fragment {
            return self.accept_final_fragment(run, page.next_cursor, retained, assembly, cx);
        }
        self.accept_continuing_fragment(run, page.next_cursor, retained, assembly)
    }

    fn accept_final_fragment(
        &mut self,
        run: RunId,
        next_cursor: Option<TranscriptCursor>,
        retained: Option<(usize, u64)>,
        mut assembly: TranscriptFragmentAssembly,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let Some(page) = assembly.finish(next_cursor) else {
            if let Some((_, previous_offset)) = retained {
                assembly.rollback_to(previous_offset);
            }
            self.restore_fragment_assembly(retained, assembly);
            return Err(INVALID);
        };
        if !self.accept_page(run, page, cx) {
            if let Some((_, previous_offset)) = retained {
                assembly.rollback_to(previous_offset);
            }
            self.restore_fragment_assembly(retained, assembly);
            return Err(MISMATCH);
        }
        if let Some((index, _)) = retained
            && let Some(loaded) = self.loaded_runs.get_mut(index)
        {
            loaded.fragment_cursor = None;
            loaded.fragment_assembly = None;
        }
        Ok(())
    }

    fn accept_continuing_fragment(
        &mut self,
        run: RunId,
        next_cursor: Option<TranscriptCursor>,
        retained: Option<(usize, u64)>,
        assembly: TranscriptFragmentAssembly,
    ) -> Result<(), &'static str> {
        let Some(cursor) = next_cursor else {
            self.restore_fragment_assembly(retained, assembly);
            return Err(INVALID);
        };
        let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        else {
            self.restore_fragment_assembly(retained, assembly);
            return Err(MISMATCH);
        };
        loaded.fragment_cursor = Some(cursor);
        loaded.fragment_assembly = Some(assembly);
        loaded.page_load_state = TranscriptPageLoadState::Loaded;
        Ok(())
    }

    fn restore_fragment_assembly(
        &mut self,
        retained: Option<(usize, u64)>,
        assembly: TranscriptFragmentAssembly,
    ) {
        if let Some((index, _)) = retained
            && let Some(loaded) = self.loaded_runs.get_mut(index)
        {
            loaded.fragment_assembly = Some(assembly);
        }
    }

    pub(in crate::transcript) fn fragment_progress(&self) -> Option<(u64, u64)> {
        self.pageable_run()
            .and_then(|loaded| loaded.fragment_assembly.as_ref())
            .map(TranscriptFragmentAssembly::progress)
    }
}
