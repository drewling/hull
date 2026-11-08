use super::{
    Actor, AnswerDecisionInput, AnswerDecisionSubmission, ArtifactRef, CommandId, CommandReceipt,
    CommitReceipt, CreateMissionInput, CreatePodInput, CreateSliceInput,
    ManualAnswerLearningStatus, ModelScope, ProjectId, RenamePodInput, RenameSeatInput, RunId,
    Runtime, RuntimeCommand, RuntimeError, SetSeatPodInput, StoreError, TaskId, workflows,
};
use hull_core::{AnswerOrigin, DecisionResponsePayload, DecisionValue, SeatId};
use std::{fs, path::PathBuf};

const MANUAL_ANSWER_LEARNING_PAGE_SIZE: usize = 100;
const MANUAL_ANSWER_LEARNING_PAGE_BUDGET: usize = 2;
const MANUAL_ANSWER_LEARNING_CONFLICT_BUDGET: usize = 3;

fn decision_receipt(command_id: CommandId) -> CommitReceipt {
    CommitReceipt {
        command_id,
        first_cursor: None,
        last_cursor: None,
        task: None,
        queue_item: None,
    }
}

impl Runtime {
    pub(super) async fn create_mission_for_lead(
        &self,
        input: CreateMissionInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.create_mission_for_lead(input, run, owner))
            .await
    }

    pub(super) async fn create_slice_for_lead(
        &self,
        input: CreateSliceInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.create_slice_for_lead(input, run, owner))
            .await
    }

    /// Commits a decision answer and performs best-effort learning from its durable journal.
    ///
    /// Eligible manual text answers register their journal source before the answer command, then
    /// drain bounded journal pages after commit until caught up. Learning failures never prevent
    /// the answer from being submitted and are reported in the returned status.
    ///
    /// # Errors
    /// Returns the authoritative answer error, or a Runtime error when the operation cannot start.
    pub async fn answer_decision_with_learning(
        &self,
        input: AnswerDecisionInput,
    ) -> Result<AnswerDecisionSubmission, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let result = self.submit_answer_decision_inner(input).await;
        if result.is_ok() {
            self.inner.routine_scheduler_changed.notify_one();
        }
        result
    }

    pub(super) async fn submit_answer_decision_inner(
        &self,
        input: AnswerDecisionInput,
    ) -> Result<AnswerDecisionSubmission, RuntimeError> {
        let eligible = input.answer.actor == Actor::User
            && input.answer.origin == AnswerOrigin::Manual
            && matches!(
                &input.answer.payload,
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Text(_)
                }
            );
        let decision = input.answer.decision;
        let answer_command = input.answer.command;
        let mut learning = if eligible {
            ManualAnswerLearningStatus::Unavailable
        } else {
            ManualAnswerLearningStatus::NotApplicable
        };
        let project = if eligible {
            if let Ok(project) = self
                .store_call(move |store| store.decision_project_for_answer(decision))
                .await
            {
                Some(project)
            } else {
                tracing::warn!(
                    stage = "pre_answer_project_lookup",
                    "manual-answer learning unavailable"
                );
                None
            }
        } else {
            None
        };
        let registration = if eligible {
            if let Some(project) = project {
                match self
                    .prepare_manual_answer_learning(project, answer_command)
                    .await
                {
                    Ok(Some(registration)) => Some(registration),
                    Ok(None) => {
                        learning = ManualAnswerLearningStatus::Disabled;
                        None
                    }
                    Err(_) => {
                        tracing::warn!(
                            stage = "pre_answer_registration",
                            "manual-answer learning unavailable"
                        );
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        self.store_call(move |store| store.answer_decision(input))
            .await?;
        if let Some(registration) = registration {
            let target = match project {
                Some(project) => self.project_event_head(project).await.ok(),
                None => None,
            };
            if let Some(target) = target
                && self
                    .drain_manual_answer_learning(
                        registration,
                        target,
                        MANUAL_ANSWER_LEARNING_PAGE_BUDGET,
                    )
                    .await
                    .unwrap_or(false)
            {
                learning = ManualAnswerLearningStatus::Drained;
            } else {
                learning = ManualAnswerLearningStatus::Unavailable;
                tracing::warn!(
                    stage = "post_answer_drain",
                    "manual-answer learning unavailable"
                );
            }
        }
        Ok(AnswerDecisionSubmission {
            receipt: decision_receipt(answer_command),
            learning,
        })
    }

    pub(crate) async fn resume_manual_answer_learning(
        &self,
        project: ProjectId,
        through: hull_core::EventCursor,
        page_budget: usize,
    ) -> Result<Option<bool>, RuntimeError> {
        if self
            .inner
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(RuntimeError::ShuttingDown);
        }
        let scope = ModelScope::Project(project);
        let model = super::user_model::default_user_model_id(&scope);
        let snapshot = match self.user_model_snapshot(model, scope.clone()).await {
            Ok(snapshot) if snapshot.controls.learn_enabled() => snapshot,
            Ok(_) | Err(RuntimeError::Store(hull_store::StoreError::UserModelNotFound)) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let source = super::user_model::manual_answer_source(project)?;
        let cursor = match self.user_behavior_cursor(project, model, source.id()).await {
            Ok(cursor) => cursor,
            Err(RuntimeError::Store(
                hull_store::StoreError::UserBehaviorCursorMissing
                | hull_store::StoreError::ControlBlocked,
            )) => return Ok(None),
            Err(error) => return Err(error),
        };
        if cursor.checkpoint_cursor < cursor.enable_cursor {
            return Ok(None);
        }
        if cursor.checkpoint_cursor >= through {
            return Ok(Some(true));
        }
        let registration = super::ManualAnswerLearningRegistration {
            model,
            scope,
            source,
            expected_state: snapshot.state_revision,
        };
        self.drain_manual_answer_learning(registration, through, page_budget)
            .await
            .map(Some)
    }

    async fn drain_manual_answer_learning(
        &self,
        registration: super::ManualAnswerLearningRegistration,
        through: hull_core::EventCursor,
        page_budget: usize,
    ) -> Result<bool, RuntimeError> {
        let super::ManualAnswerLearningRegistration {
            model,
            scope,
            source,
            mut expected_state,
        } = registration;
        let ModelScope::Project(project) = scope else {
            return Err(RuntimeError::InvalidUserModelInput);
        };
        let mut pages = 0;
        let mut conflicts = 0;
        loop {
            if self
                .inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(RuntimeError::ShuttingDown);
            }
            let cursor = self
                .user_behavior_cursor(project, model, source.id())
                .await?;
            if cursor.checkpoint_cursor >= through {
                return Ok(true);
            }
            if pages >= page_budget || conflicts >= MANUAL_ANSWER_LEARNING_CONFLICT_BUDGET {
                return Ok(false);
            }
            let progress = match self
                .ingest_user_behavior_from_cursor_through(
                    CommandId::new(),
                    model,
                    ModelScope::Project(project),
                    source.clone(),
                    expected_state,
                    MANUAL_ANSWER_LEARNING_PAGE_SIZE,
                    Some(through),
                )
                .await
            {
                Ok(progress) => {
                    pages += 1;
                    progress
                }
                Err(error) if error.is_revision_conflict() => {
                    conflicts += 1;
                    let cursor = self
                        .user_behavior_cursor(project, model, source.id())
                        .await?;
                    if cursor.checkpoint_cursor >= through {
                        return Ok(true);
                    }
                    expected_state = self
                        .user_model_snapshot(model, ModelScope::Project(project))
                        .await?
                        .state_revision;
                    tokio::task::yield_now().await;
                    continue;
                }
                Err(error) => return Err(error),
            };
            expected_state = progress.state_revision;
            if progress.next_cursor >= through {
                return Ok(true);
            }
            tokio::task::yield_now().await;
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "This exhaustively routes direct Store commands; task-input validation is delegated below."
    )]
    pub(super) async fn submit_store_command(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommandReceipt, RuntimeError> {
        if let RuntimeCommand::CreateTaskWithInput {
            command_id,
            project,
            task,
            title,
            queue_item,
            owner,
            input,
        } = command
        {
            return self
                .create_task_with_input(hull_store::CreateTaskWithInput {
                    command_id,
                    project,
                    task,
                    title,
                    queue_item,
                    owner,
                    input,
                })
                .await;
        }
        match command {
            RuntimeCommand::CreateProject {
                command_id,
                project,
                name,
                root,
            } => self.create_project(command_id, project, name, root).await,
            RuntimeCommand::RenameProject {
                command_id,
                project,
                name,
            } => {
                self.store_call(move |store| store.rename_project(command_id, project, &name))
                    .await
            }
            RuntimeCommand::ArchiveProject {
                command_id,
                project,
                archived,
            } => {
                self.store_call(move |store| {
                    store.set_project_archived(command_id, project, archived)
                })
                .await
            }
            RuntimeCommand::ReorderProject {
                command_id,
                project,
                before,
            } => {
                self.store_call(move |store| store.reorder_project(command_id, project, before))
                    .await
            }
            RuntimeCommand::CreateSeat {
                command_id,
                project,
                seat,
                name,
                role,
            } => {
                self.create_seat(command_id, project, seat, name, role)
                    .await
            }
            RuntimeCommand::CreateSeatWithPurpose {
                command_id,
                project,
                seat,
                name,
                role,
                purpose,
            } => {
                self.create_seat_with_purpose(command_id, project, seat, name, role, purpose)
                    .await
            }
            RuntimeCommand::CreatePod(_)
            | RuntimeCommand::RenamePod(_)
            | RuntimeCommand::RenameSeat(_)
            | RuntimeCommand::SetSeatPod(_) => {
                Err(RuntimeError::Store(StoreError::ProjectLeadUnavailable))
            }
            RuntimeCommand::CreateTask {
                command_id,
                project,
                task,
                title,
                queue_item,
                owner,
            } => {
                self.create_task(command_id, project, task, title, queue_item, owner)
                    .await
            }
            RuntimeCommand::SetWorkExecutionInput {
                command_id,
                project,
                task,
                actor,
                expected_revision,
                input,
            } => {
                self.set_work_execution_input(
                    command_id,
                    project,
                    task,
                    actor,
                    expected_revision,
                    input,
                )
                .await
            }
            RuntimeCommand::CreateDecision(input) => {
                let command_id = input.command_id;
                self.store_call(move |store| store.create_decision(input))
                    .await?;
                Ok(decision_receipt(command_id))
            }
            RuntimeCommand::AdvanceDecisionRoute(input) => {
                let command_id = input.command_id;
                self.store_call(move |store| store.advance_decision_route(input))
                    .await?;
                Ok(decision_receipt(command_id))
            }
            RuntimeCommand::CancelDecision(input) => {
                let command_id = input.command_id;
                self.store_call(move |store| store.cancel_decision(input))
                    .await?;
                Ok(decision_receipt(command_id))
            }
            _ => Err(RuntimeError::InvalidCommandDispatch),
        }
    }

    async fn create_task_with_input(
        &self,
        creation: hull_store::CreateTaskWithInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let hull_store::CreateTaskWithInput {
            command_id,
            project,
            task,
            title,
            queue_item,
            owner,
            input,
        } = creation;
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = input.clone();
        self.blocking_call(move || {
            workflows::read_work_execution_input(&artifact_root, project, &artifact)
        })
        .await?;
        let receipt = self
            .store_call(move |store| {
                store.create_task_with_input(hull_store::CreateTaskWithInput {
                    command_id,
                    project,
                    task,
                    title,
                    queue_item,
                    owner,
                    input,
                })
            })
            .await?;
        #[cfg(test)]
        if let Ok(mut hook) = self.inner.cli_task_created_hook.lock()
            && let Some(hook) = hook.take()
        {
            hook(task);
        }
        Ok(receipt)
    }

    pub(super) async fn create_pod_for_lead(
        &self,
        input: CreatePodInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.create_pod_for_lead(input, run, owner))
            .await
    }

    pub(super) async fn rename_pod_for_lead(
        &self,
        input: RenamePodInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.rename_pod_for_lead(input, run, owner))
            .await
    }

    pub(super) async fn rename_seat_for_lead(
        &self,
        input: RenameSeatInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.rename_seat_for_lead(input, run, owner))
            .await
    }

    pub(super) async fn set_seat_pod_for_lead(
        &self,
        input: SetSeatPodInput,
        run: RunId,
        owner: SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.set_seat_pod_for_lead(input, run, owner))
            .await
    }

    async fn create_task(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: String,
        queue_item: hull_core::QueueItemId,
        owner: hull_core::SeatId,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| {
            store.create_task(command_id, project, task, &title, queue_item, owner)
        })
        .await
    }

    async fn create_seat(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: hull_core::SeatId,
        name: String,
        role: String,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| store.create_seat(command_id, project, seat, &name, &role))
            .await
    }

    async fn create_seat_with_purpose(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: hull_core::SeatId,
        name: String,
        role: String,
        purpose: String,
    ) -> Result<CommitReceipt, RuntimeError> {
        self.store_call(move |store| {
            store.create_seat_with_purpose(command_id, project, seat, &name, &role, Some(&purpose))
        })
        .await
    }

    async fn set_work_execution_input(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        input: ArtifactRef,
    ) -> Result<CommitReceipt, RuntimeError> {
        if actor != Actor::User {
            return Err(RuntimeError::Store(
                StoreError::WorkExecutionInputNotAuthorized,
            ));
        }
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = input.clone();
        self.blocking_call(move || {
            workflows::read_work_execution_input(&artifact_root, project, &artifact)
        })
        .await?;
        self.store_call(move |store| {
            store.set_work_execution_input(
                command_id,
                project,
                task,
                actor,
                expected_revision,
                input,
            )
        })
        .await
    }

    async fn create_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: String,
        root: Option<PathBuf>,
    ) -> Result<CommitReceipt, RuntimeError> {
        let root = match root {
            Some(path) => Some(
                self.blocking_call(move || {
                    let canonical =
                        fs::canonicalize(path).map_err(|_| RuntimeError::InvalidProjectRoot)?;
                    if !canonical.is_dir() || canonical.to_str().is_none() {
                        return Err(RuntimeError::InvalidProjectRoot);
                    }
                    Ok(canonical)
                })
                .await?,
            ),
            None => None,
        };
        self.store_call(move |store| match root {
            Some(root) => store.create_project_with_root(command_id, project, &name, &root),
            None => store.create_project(command_id, project, &name),
        })
        .await
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    #[tokio::test]
    async fn store_dispatch_rejects_a_command_for_another_dispatcher() {
        let root = tempfile::tempdir().expect("scratch directory is available");
        let runtime = crate::tests::test_runtime(root.path());

        let result = runtime
            .submit_store_command(RuntimeCommand::Cancel {
                command_id: CommandId::new(),
                run: RunId::new(),
            })
            .await;

        assert!(matches!(result, Err(RuntimeError::InvalidCommandDispatch)));
    }
}
