use super::*;

const INVALID: &str =
    "This transcript message is incomplete or invalid and remains hidden. Retry to reload it.";
const MISMATCH: &str = "This transcript page no longer matches the selected seat.";

impl TranscriptView {
    pub(in crate::transcript) fn accept_content_page(
        &mut self,
        requested_run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        page: TranscriptPage,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if page.fragment.is_some() {
            self.accept_fragment_page(requested_run, requested_cursor, page, cx)?;
        } else {
            self.accept_unfragmented_page(requested_run, requested_cursor, page, cx)?;
        }
        if requested_cursor.is_none()
            && self
                .run_descriptors
                .first()
                .is_some_and(|item| item.run == requested_run)
        {
            self.initial_history = InitialHistory::Loaded;
        }
        Ok(())
    }

    fn accept_unfragmented_page(
        &mut self,
        run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        page: TranscriptPage,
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
        self.accept_page(
            run,
            page,
            requested_cursor.and_then(TranscriptCursor::after_sequence),
            cx,
        )
        .then_some(())
        .ok_or(MISMATCH)
    }

    fn accept_fragment_page(
        &mut self,
        run: RunId,
        requested_cursor: Option<TranscriptCursor>,
        mut page: TranscriptPage,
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
        let mut assembly = match existing {
            Some(assembly) => assembly,
            None => TranscriptFragmentAssembly::new(self.target, run, requested_cursor, &page)
                .ok_or(INVALID)?,
        };
        let previous_offset = assembly.progress().0;
        let retained_prefix = previous_offset > 0;
        let Some(final_fragment) = assembly.append(&mut page) else {
            self.restore_fragment_assembly(run, retained_prefix, assembly);
            return Err(INVALID);
        };
        if final_fragment {
            let mut rollback_state = Some((assembly, previous_offset));
            return self.accept_final_fragment(run, page.next_cursor, &mut rollback_state, cx);
        }
        self.accept_continuing_fragment(run, page.next_cursor, retained_prefix, assembly)
    }

    fn accept_final_fragment(
        &mut self,
        run: RunId,
        next_cursor: Option<TranscriptCursor>,
        rollback_state: &mut Option<(TranscriptFragmentAssembly, u64)>,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let Some((assembly, _)) = rollback_state.as_ref() else {
            return Err(INVALID);
        };
        let Some(completed_page) = assembly.finish(next_cursor) else {
            self.restore_failed_final_fragment(run, rollback_state);
            return Err(INVALID);
        };
        if !self.accept_page(run, completed_page, assembly.after_sequence(), cx) {
            self.restore_failed_final_fragment(run, rollback_state);
            return Err(MISMATCH);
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

    fn restore_failed_final_fragment(
        &mut self,
        run: RunId,
        rollback_state: &mut Option<(TranscriptFragmentAssembly, u64)>,
    ) {
        if let Some((mut assembly, previous_offset)) = rollback_state.take() {
            assembly.rollback_to(previous_offset);
            self.restore_fragment_assembly(run, previous_offset > 0, assembly);
        }
    }

    fn accept_continuing_fragment(
        &mut self,
        run: RunId,
        next_cursor: Option<TranscriptCursor>,
        retained_prefix: bool,
        assembly: TranscriptFragmentAssembly,
    ) -> Result<(), &'static str> {
        let Some(cursor) = next_cursor else {
            self.restore_fragment_assembly(run, retained_prefix, assembly);
            return Err(INVALID);
        };
        let Some(loaded) = self
            .loaded_runs
            .iter_mut()
            .find(|loaded| loaded.metadata.run == run)
        else {
            self.restore_fragment_assembly(run, retained_prefix, assembly);
            return Err(MISMATCH);
        };
        loaded.fragment_cursor = Some(cursor);
        loaded.fragment_assembly = Some(assembly);
        loaded.page_load_state = TranscriptPageLoadState::Loaded;
        Ok(())
    }

    fn restore_fragment_assembly(
        &mut self,
        run: RunId,
        retained_prefix: bool,
        assembly: TranscriptFragmentAssembly,
    ) {
        if retained_prefix
            && let Some(loaded) = self
                .loaded_runs
                .iter_mut()
                .find(|loaded| loaded.metadata.run == run)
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
