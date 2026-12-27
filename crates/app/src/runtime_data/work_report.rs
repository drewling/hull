//! One read of a task's whole completion report, for every screen that shows one.

use super::{ProjectLoadError, RuntimeProjectData};
use hull_core::{ProjectId, TaskId, WorkOutcomeKind, WorkOutcomePage};

/// A completion report with all of its pages.
pub(crate) struct WorkReport {
    pub text: String,
    pub evidence: Vec<hull_core::ArtifactRef>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReportError {
    /// The read failed; the same read can be tried again.
    Request,
    /// The result was revised while it was being read.
    Changed,
    /// What was returned belongs to other work.
    Unlinked,
}

impl From<&ProjectLoadError> for ReportError {
    fn from(error: &ProjectLoadError) -> Self {
        if error.is_revision_conflict() {
            Self::Changed
        } else {
            Self::Request
        }
    }
}

impl RuntimeProjectData {
    /// Reads `task`'s report to its end. `revision` is the one the caller is showing, or
    /// whichever the first page has. `None` when no result is declared.
    pub(crate) async fn work_report(
        &self,
        task: TaskId,
        revision: Option<u64>,
    ) -> Result<Option<WorkReport>, ReportError> {
        let mut pages = ReportPages::new(self.project(), task, revision);
        let mut cursor = None;
        loop {
            let page = self
                .work_outcome_page(task, cursor)
                .await
                .map_err(|error| ReportError::from(&error))?;
            let Some(page) = page else {
                return if pages.revision.is_some() && !pages.report.text.is_empty() {
                    Err(ReportError::Changed)
                } else {
                    Ok(None)
                };
            };
            cursor = pages.push(page)?;
            if cursor.is_none() {
                return Ok(Some(pages.report));
            }
        }
    }
}

struct ReportPages {
    project: ProjectId,
    task: TaskId,
    revision: Option<u64>,
    report: WorkReport,
}

impl ReportPages {
    fn new(project: ProjectId, task: TaskId, revision: Option<u64>) -> Self {
        Self {
            project,
            task,
            revision,
            report: WorkReport {
                text: String::new(),
                evidence: Vec::new(),
            },
        }
    }

    /// Adds the next page and returns the cursor of the one after it.
    fn push(
        &mut self,
        page: WorkOutcomePage,
    ) -> Result<Option<hull_core::WorkOutcomeCursor>, ReportError> {
        if page.project != self.project || page.task != self.task {
            return Err(ReportError::Unlinked);
        }
        if page.kind != WorkOutcomeKind::Completion || page.source_task != self.task {
            return Err(ReportError::Unlinked);
        }
        let report = &mut self.report;
        // A page must continue where the last ended, and one with more to come must add something.
        if *self.revision.get_or_insert(page.outcome_revision) != page.outcome_revision
            || page.text_offset != report.text.len() as u64
            || page.evidence_offset != report.evidence.len() as u64
            || (page.next_cursor.is_some() && page.text.is_empty() && page.evidence.is_empty())
        {
            return Err(ReportError::Changed);
        }
        report.text.push_str(&page.text);
        report.evidence.extend(page.evidence);
        if page.next_cursor.is_none()
            && (report.text.len() as u64 != page.total_text_bytes
                || report.evidence.len() as u64 != page.total_evidence)
        {
            return Err(ReportError::Changed);
        }
        Ok(page.next_cursor)
    }
}

#[cfg(test)]
mod tests;
