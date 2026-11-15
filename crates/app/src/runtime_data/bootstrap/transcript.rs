//! Runtime-owned transcript reads, using the same bounded executor as other app reads.
use super::{ProjectLoadError, ReadAdmission, RuntimeHostData, map_join_error};
use crate::seat_view::SeatViewTarget;
use hull_core::{Message, MessageId, ProjectId, RunId, Timestamp, TranscriptCursor};
use hull_runtime::{
    RuntimeError, SeatTranscriptRun, TranscriptContentPage, TranscriptMessageBlock,
};

const TRANSCRIPT_PAGE_LIMIT: usize = 50;
const TRANSCRIPT_PAGE_MAX_BYTES: usize = 1_048_576;

impl RuntimeHostData {
    /// Load this seat's runs newest first with each task's original user input.
    pub(crate) async fn load_seat_transcript_runs(
        &self,
        target: SeatViewTarget,
    ) -> Result<Vec<SeatTranscriptRun>, ProjectLoadError> {
        let Some(guard) = self.tracker.begin_when_available().await else {
            return Err(ProjectLoadError::ExecutorStopped);
        };
        let runtime = self.runtime.clone();
        let project = target.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.seat_transcript_runs(project, target.seat).await
            })
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }

    /// Load bounded pages until a message is complete and verified before returning it.
    ///
    /// Fragment assembly uses O(message size) memory. No partial message or fragment cursor escapes.
    pub(crate) async fn load_complete_transcript_content_page(
        &self,
        target: SeatViewTarget,
        run: RunId,
        after: Option<TranscriptCursor>,
    ) -> Result<Option<TranscriptContentPage>, ProjectLoadError> {
        if after.is_some_and(|cursor| cursor.fragment().is_some()) {
            return Ok(None);
        }
        let mut page = self
            .load_transcript_content_page(target, run, after)
            .await?;
        if page.fragment.is_none() {
            return Ok(page
                .next_cursor
                .is_none_or(|cursor| cursor.fragment().is_none())
                .then_some(page));
        }
        let Some(mut assembly) = TranscriptFragmentAssembly::new(target, run, after, &page) else {
            return Ok(None);
        };
        loop {
            let Some(final_fragment) = assembly.append(&mut page) else {
                return Ok(None);
            };
            if final_fragment {
                return Ok(assembly.finish(page.next_cursor));
            }
            let Some(cursor) = page.next_cursor else {
                return Ok(None);
            };
            page = self
                .load_transcript_content_page(target, run, Some(cursor))
                .await?;
        }
    }

    /// Load one bounded page of verified transcript content for this seat's run.
    pub(crate) async fn load_transcript_content_page(
        &self,
        target: SeatViewTarget,
        run: RunId,
        after: Option<TranscriptCursor>,
    ) -> Result<TranscriptContentPage, ProjectLoadError> {
        let project = target.project;
        if after.is_some_and(|cursor| cursor.project() != project || cursor.run() != run) {
            return Err(ProjectLoadError::from(RuntimeError::InvalidProjectCommand));
        }
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .transcript_content_page(
                        project,
                        run,
                        after,
                        TRANSCRIPT_PAGE_LIMIT,
                        TRANSCRIPT_PAGE_MAX_BYTES,
                    )
                    .await
            })
            .await
            .map_err(map_join_error)?
            .map_err(ProjectLoadError::from)
    }
}

struct TranscriptFragmentAssembly {
    project: Option<ProjectId>,
    run: RunId,
    high_water_sequence: u64,
    after_sequence: Option<u64>,
    sequence: u64,
    message: MessageId,
    total_bytes: u64,
    committed_at: Option<Timestamp>,
    next_offset: u64,
    serialized: String,
}

impl TranscriptFragmentAssembly {
    fn new(
        target: SeatViewTarget,
        run: RunId,
        after: Option<TranscriptCursor>,
        page: &TranscriptContentPage,
    ) -> Option<Self> {
        let high_water_sequence = page.high_water_sequence?;
        let fragment = page.fragment.as_ref()?;
        if page.project != target.project
            || page.run != run
            || !page.blocks.is_empty()
            || fragment.offset != 0
            || fragment.total_bytes == 0
            || usize::try_from(fragment.total_bytes).is_err()
            || fragment.sequence > high_water_sequence
        {
            return None;
        }
        if after.is_some_and(|cursor| {
            cursor.fragment().is_some()
                || cursor.project() != page.project
                || cursor.run() != run
                || cursor.high_water_sequence() != high_water_sequence
        }) {
            return None;
        }
        let after_sequence = after.and_then(TranscriptCursor::after_sequence);
        if after_sequence.map_or(fragment.sequence > 1, |sequence| {
            sequence.checked_add(1) != Some(fragment.sequence)
        }) {
            return None;
        }
        Some(Self {
            project: page.project,
            run,
            high_water_sequence,
            after_sequence,
            sequence: fragment.sequence,
            message: fragment.message,
            total_bytes: fragment.total_bytes,
            committed_at: fragment.committed_at,
            next_offset: 0,
            serialized: String::new(),
        })
    }

    fn append(&mut self, page: &mut TranscriptContentPage) -> Option<bool> {
        if page.project != self.project
            || page.run != self.run
            || page.high_water_sequence != Some(self.high_water_sequence)
            || !page.blocks.is_empty()
        {
            return None;
        }
        let fragment = page.fragment.take()?;
        if fragment.sequence != self.sequence
            || fragment.message != self.message
            || fragment.total_bytes != self.total_bytes
            || fragment.committed_at != self.committed_at
            || fragment.offset != self.next_offset
            || fragment.json.is_empty()
        {
            return None;
        }
        let fragment_length = u64::try_from(fragment.json.len()).ok()?;
        let next_offset = self.next_offset.checked_add(fragment_length)?;
        if next_offset > self.total_bytes
            || fragment.final_fragment != (next_offset == self.total_bytes)
        {
            return None;
        }
        if !self.valid_next_cursor(page.next_cursor, next_offset, fragment.final_fragment) {
            return None;
        }
        self.serialized.try_reserve(fragment.json.len()).ok()?;
        self.serialized.push_str(&fragment.json);
        self.next_offset = next_offset;
        Some(fragment.final_fragment)
    }

    fn valid_next_cursor(
        &self,
        cursor: Option<TranscriptCursor>,
        next_offset: u64,
        final_fragment: bool,
    ) -> bool {
        if final_fragment {
            if self.sequence == self.high_water_sequence {
                cursor.is_none()
            } else {
                cursor.is_some_and(|cursor| {
                    cursor.project() == self.project
                        && cursor.run() == self.run
                        && cursor.high_water_sequence() == self.high_water_sequence
                        && cursor.after_sequence() == Some(self.sequence)
                        && cursor.fragment().is_none()
                })
            }
        } else {
            cursor.is_some_and(|cursor| {
                cursor.project() == self.project
                    && cursor.run() == self.run
                    && cursor.high_water_sequence() == self.high_water_sequence
                    && cursor.after_sequence() == self.after_sequence
                    && cursor.fragment().is_some_and(|position| {
                        position.sequence == self.sequence
                            && position.message == self.message
                            && position.offset == next_offset
                            && position.total_bytes == self.total_bytes
                    })
            })
        }
    }

    fn finish(self, next_cursor: Option<TranscriptCursor>) -> Option<TranscriptContentPage> {
        if self.next_offset != self.total_bytes {
            return None;
        }
        let message = serde_json::from_str::<Message>(&self.serialized).ok()?;
        if message.id() != self.message {
            return None;
        }
        Some(TranscriptContentPage {
            project: self.project,
            run: self.run,
            high_water_sequence: Some(self.high_water_sequence),
            blocks: vec![TranscriptMessageBlock {
                sequence: self.sequence,
                message,
                committed_at: self.committed_at,
            }],
            fragment: None,
            next_cursor,
        })
    }
}
