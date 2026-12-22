//! Runtime-owned transcript reads, using the same bounded executor as other app reads.
use super::{ProjectLoadError, RuntimeHostData};
use crate::seat_view::SeatViewTarget;
use hull_core::{
    Message, MessageId, ProjectId, RunId, Timestamp, TranscriptCursor, TranscriptMessageBlock,
    TranscriptPage,
};
use hull_runtime::{RuntimeError, SeatTranscriptRun};

const PAGE_ADMISSION_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
const TRANSCRIPT_PAGE_LIMIT: usize = 50;
const TRANSCRIPT_PAGE_MAX_BYTES: usize = 1_048_576;

impl RuntimeHostData {
    /// Load this seat's runs newest first with each task's original user input.
    pub(crate) async fn load_seat_transcript_runs(
        &self,
        target: SeatViewTarget,
    ) -> Result<Vec<SeatTranscriptRun>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        let project = target.project;
        self.tracker
            .wait_and_drain(&self.executor, async move {
                runtime.seat_transcript_runs(project, target.seat).await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    /// Restore the seat's last context reading on the Runtime executor.
    pub(crate) async fn restore_context_usage(
        &self,
        target: SeatViewTarget,
    ) -> Result<Option<(RunId, hull_runtime::ContextUsageState)>, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.tracker
            .wait_and_drain(&self.executor, async move {
                runtime
                    .restore_context_usage(target.project, target.seat)
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    /// Search this seat's saved chat, newest first, for one page of matches.
    pub(crate) async fn search_seat_chat(
        &self,
        target: SeatViewTarget,
        query: String,
        cursor: Option<String>,
    ) -> Result<hull_runtime::ChatHistoryPage, ProjectLoadError> {
        let runtime = self.runtime.clone();
        self.tracker
            .wait_and_drain(&self.executor, async move {
                runtime
                    .search_chat_history(target.project, Some(target.seat), query, cursor)
                    .await
            })
            .await
            .map_err(ProjectLoadError::from)?
            .map_err(ProjectLoadError::from)
    }

    /// Load one bounded page of transcript content; oversized-message fragments are unverified.
    pub(crate) async fn load_transcript_page(
        &self,
        target: SeatViewTarget,
        run: RunId,
        after: Option<TranscriptCursor>,
        shell_completion_wakes: Vec<RunId>,
    ) -> Result<(TranscriptPage, Vec<(RunId, Vec<hull_core::ToolResult>)>), ProjectLoadError>
    {
        let project = target.project;
        if after.is_some_and(|cursor| cursor.project() != project || cursor.run() != run) {
            return Err(ProjectLoadError::from(RuntimeError::InvalidProjectCommand));
        }
        let runtime = self.runtime.clone();
        let tracker = self.tracker.clone();
        self.executor
            .spawn(async move {
                // Stop refreshes several views at once. Bound admission, not the database read.
                let _guard =
                    tokio::time::timeout(PAGE_ADMISSION_WAIT, tracker.begin_when_available())
                        .await
                        .map_err(|_| ProjectLoadError::Busy)?
                        .ok_or(ProjectLoadError::ExecutorStopped)?;
                let page = runtime
                    .transcript_page(
                        project,
                        run,
                        after,
                        TRANSCRIPT_PAGE_LIMIT,
                        TRANSCRIPT_PAGE_MAX_BYTES,
                    )
                    .await
                    .map_err(ProjectLoadError::from)?;
                let mut completions = Vec::new();
                for wake in shell_completion_wakes {
                    if let Some(completion) = runtime
                        .shell_completion_activity(project, wake)
                        .await
                        .map_err(ProjectLoadError::from)?
                    {
                        completions.push(completion);
                    }
                }
                Ok((page, completions))
            })
            .await
            .map_err(super::map_join_error)?
    }
}

#[derive(Clone)]
pub(crate) struct TranscriptFragmentAssembly {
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
    /// The sequence the assembled page started after; None for a run's first page.
    pub(crate) fn after_sequence(&self) -> Option<u64> {
        self.after_sequence
    }

    pub(crate) fn new(
        target: SeatViewTarget,
        run: RunId,
        after: Option<TranscriptCursor>,
        page: &TranscriptPage,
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

    pub(crate) fn append(&mut self, page: &mut TranscriptPage) -> Option<bool> {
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

    pub(crate) fn progress(&self) -> (u64, u64) {
        (self.next_offset, self.total_bytes)
    }

    pub(crate) fn rollback_to(&mut self, offset: u64) -> bool {
        let Ok(offset) = usize::try_from(offset) else {
            return false;
        };
        if offset > self.serialized.len() || !self.serialized.is_char_boundary(offset) {
            return false;
        }
        let Ok(next_offset) = u64::try_from(offset) else {
            return false;
        };
        self.serialized.truncate(offset);
        self.next_offset = next_offset;
        true
    }

    pub(crate) fn finish(&self, next_cursor: Option<TranscriptCursor>) -> Option<TranscriptPage> {
        if self.next_offset != self.total_bytes {
            return None;
        }
        let message = serde_json::from_str::<Message>(&self.serialized).ok()?;
        if message.id() != self.message {
            return None;
        }
        Some(TranscriptPage {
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
