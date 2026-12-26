//! Hull's prompts, project instructions and seat role prompts, read and saved through the Runtime.

use super::RuntimeHostData;
use hull_core::{ContentHash, ProjectId, SeatId};
use hull_runtime::{
    ProjectInstructions, Prompt, PromptContextSnapshot, PromptId, Prompts, RuntimeError,
};

/// A seat whose prompt can be inspected; `project` is `None` for Hull chat.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SeatChoice {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub name: String,
    /// The name with its project.
    pub label: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InstructionsError {
    /// The file changed since it was read.
    Changed,
    TooLarge,
    Failed,
}

impl RuntimeHostData {
    async fn instructions_operation<T: Send + 'static>(
        &self,
        future: impl Future<Output = Result<T, RuntimeError>> + Send + 'static,
    ) -> Result<T, InstructionsError> {
        self.tracker
            .drain_operation(&self.executor, future)
            .await
            .map_err(|_| InstructionsError::Failed)?
            .map_err(|error| match error {
                RuntimeError::HullInstructionsChanged => InstructionsError::Changed,
                RuntimeError::HullInstructionsTooLarge => InstructionsError::TooLarge,
                _ => InstructionsError::Failed,
            })
    }

    pub(crate) async fn prompts(&self) -> Result<Prompts, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move { runtime.prompts().await })
            .await
    }

    /// Blank `text` removes the saved edit so the shipped text applies.
    pub(crate) async fn save_prompt(
        &self,
        id: PromptId,
        text: String,
        expected_revision: ContentHash,
    ) -> Result<Prompt, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move {
            runtime.save_prompt(id, text, expected_revision).await
        })
        .await
    }

    /// Hull chat, then every project's seats.
    pub(crate) async fn seat_choices(
        &self,
        projects: Vec<(ProjectId, String)>,
    ) -> Result<Vec<SeatChoice>, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move {
            let mut choices = vec![SeatChoice {
                project: None,
                seat: runtime.hull_seat_id(),
                name: "Hull chat".into(),
                label: "Hull chat".into(),
            }];
            for (project, project_name) in projects {
                let roster = runtime
                    .project_roster(project, super::PROJECT_SEAT_LIMIT)
                    .await?;
                choices.extend(roster.seats.into_iter().map(|seat| SeatChoice {
                    project: Some(project),
                    seat: seat.id,
                    label: format!("{}  ·  {project_name}", seat.name),
                    name: seat.name,
                }));
            }
            Ok(choices)
        })
        .await
    }

    pub(crate) async fn prompt_context(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<PromptContextSnapshot, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move { runtime.prompt_context(project, seat).await })
            .await
    }

    pub(crate) async fn project_instructions(
        &self,
        project: ProjectId,
    ) -> Result<ProjectInstructions, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move { runtime.project_instructions(project).await })
            .await
    }

    pub(crate) async fn save_project_instructions(
        &self,
        project: ProjectId,
        text: String,
        expected_revision: ContentHash,
    ) -> Result<ProjectInstructions, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move {
            runtime
                .save_project_instructions(project, text, expected_revision)
                .await
        })
        .await
    }

    pub(crate) async fn seat_role_prompt(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<String>, InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move { runtime.seat_role_prompt(project, seat).await })
            .await
    }

    /// `None` clears the role prompt.
    pub(crate) async fn set_seat_role_prompt(
        &self,
        project: ProjectId,
        seat: SeatId,
        role_prompt: Option<String>,
    ) -> Result<(), InstructionsError> {
        let runtime = self.runtime.clone();
        self.instructions_operation(async move {
            runtime
                .set_seat_role_prompt(project, seat, role_prompt)
                .await
        })
        .await
    }
}
