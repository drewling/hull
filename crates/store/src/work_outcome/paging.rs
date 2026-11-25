mod evidence_artifact;
mod outcome;

pub use evidence_artifact::WorkEvidenceArtifactPageAuthorization;
pub(crate) use outcome::decode_text_page;

use super::Store;
use crate::{ProjectId, StoreError, validate_project_exists, validate_run_attempt_owner};
use hull_core::{
    AttemptId, RunContext, WorkEvidenceArtifactCursor, WorkEvidenceArtifactSelection,
    WorkOutcomeCursor, WorkOutcomePage,
};
use rusqlite::TransactionBehavior;

impl Store {
    /// Reads a bounded page for a task in a project authorized for the user.
    ///
    /// Authorization is checked before task lookup and within the same read transaction as the
    /// declaration page. `None` means the existing task has no canonical outcome declaration.
    pub fn get_work_outcome_page_for_user(
        &self,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        task: hull_core::TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, StoreError> {
        if !authorized_projects.contains(&project) {
            return Err(StoreError::WorkNotAuthorized);
        }
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let page = outcome::load_page(&transaction, project, task, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads a bounded page for a task in the live run owner's project.
    ///
    /// The run, attempt and owner are revalidated on every page; the cursor is not authority.
    pub fn get_work_outcome_page_for_run_owner(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        task: hull_core::TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, StoreError> {
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project =
                validate_run_attempt_owner(&transaction, context.run, attempt, context.owner)?;
            let page = outcome::load_page(&transaction, project, task, cursor.as_ref())?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Authorizes one bounded artifact page for a user-selected canonical outcome reference.
    pub fn get_work_evidence_artifact_page_for_user(
        &self,
        authorized_projects: &[ProjectId],
        selection: WorkEvidenceArtifactSelection,
        cursor: Option<WorkEvidenceArtifactCursor>,
    ) -> Result<WorkEvidenceArtifactPageAuthorization, StoreError> {
        if !authorized_projects.contains(&selection.project) {
            return Err(StoreError::WorkNotAuthorized);
        }
        let key_file = self.inner.cursor_key_file.as_ref();
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, selection.project)?;
            let artifact = outcome::selected_evidence_artifact(&transaction, selection)?;
            let page = evidence_artifact::authorize_evidence_artifact_page(
                selection,
                artifact,
                cursor.as_ref(),
                key_file,
            )?;
            transaction.commit()?;
            Ok(page)
        })
    }
}
