use super::{
    Actor, ArtifactRef, CommandId, CreateWorkInput, ProjectId, RunId, Scope, SeatId, Store,
    StoreError, TaskId, parse_id, validate_project_exists, validate_scope_parents,
    validate_seat_membership,
};
use hull_core::{CreateMissionInput, CreateSliceInput};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// Input for atomically creating a task and its pinned user message.
pub struct CreateTaskWithInput {
    pub project: ProjectId,
    pub task: TaskId,
    pub title: String,
    pub owner: SeatId,
    pub input: ArtifactRef,
}

pub(super) fn persist_create_work(
    transaction: &rusqlite::Transaction<'_>,
    input: &CreateWorkInput,
) -> Result<(), StoreError> {
    validate_scope_parents(transaction, &input.scope)?;
    validate_seat_membership(transaction, input.scope.project(), input.owner)?;
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title,accepted_at,owner,mission_id,slice_id,outcome,done_condition,source_revision_json,work_order)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,(SELECT COALESCE(MAX(work_order),-1)+1 FROM tasks WHERE project_id=?2))",
        params![
            input.task.to_string(),
            input.scope.project().to_string(),
            input.title,
            None::<String>,
            input.owner.to_string(),
            input.scope.mission().map(|id| id.to_string()),
            input.scope.slice().map(|id| id.to_string()),
            input.outcome,
            input.done_condition,
            serde_json::to_string(&input.source_revision)?
        ],
    )?;
    Ok(())
}

impl Store {
    /// Creates a mission in a project atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the project is missing, the mission ID already exists, or persistence fails.
    pub fn create_mission(&self, input: CreateMissionInput) -> Result<(), StoreError> {
        self.create_mission_inner(input, None)
    }

    /// Creates a mission for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or membership is invalid, or the command fails.
    pub fn create_mission_for_run_owner(
        &self,
        input: CreateMissionInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.create_mission_inner(input, Some((run, seat)))
    }

    fn create_mission_inner(
        &self,
        input: CreateMissionInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some((run, seat)) = run_owner {
                super::team_composition::validate_seat_mutation(
                    &transaction,
                    input.project,
                    Actor::Seat(seat),
                    Some((run, seat)),
                )?;
            }
            validate_project_exists(&transaction, input.project)?;
            let CreateMissionInput { name, goal, done_condition, .. } = input;
            transaction.execute(
                "INSERT INTO missions(id,project_id,name,goal,done_condition) VALUES(?1,?2,?3,?4,?5)",
                params![
                    input.mission.to_string(),
                    input.project.to_string(),
                    name,
                    goal,
                    done_condition
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates a slice under an existing project mission.
    ///
    /// # Errors
    ///
    /// Returns an error if the parent mission is invalid, the slice ID already exists, or persistence fails.
    pub fn create_slice(&self, input: CreateSliceInput) -> Result<(), StoreError> {
        self.create_slice_inner(input, None)
    }

    /// Creates a slice for a verified project run owner under an existing mission.
    ///
    /// Run ownership and membership are checked in the same transaction as the slice write.
    ///
    /// # Errors
    ///
    /// Returns an error if the run owner or parent mission is invalid, or persistence fails.
    pub fn create_slice_for_run_owner(
        &self,
        input: CreateSliceInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.create_slice_inner(input, Some((run, seat)))
    }

    fn create_slice_inner(
        &self,
        input: CreateSliceInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if input.parent.mission().is_none() || input.parent.slice().is_some() {
                return Err(StoreError::MissionNotFound);
            }
            if let Some((run, seat)) = run_owner {
                super::team_composition::validate_seat_mutation(
                    &transaction,
                    input.parent.project(),
                    Actor::Seat(seat),
                    Some((run, seat)),
                )?;
            }
            validate_scope_parents(&transaction, &input.parent)?;
            let mission = input.parent.mission().ok_or(StoreError::MissionNotFound)?;
            transaction.execute(
                "INSERT INTO slices(id,project_id,mission_id,name) VALUES(?1,?2,?3,?4)",
                params![
                    input.slice.to_string(),
                    input.parent.project().to_string(),
                    mission.to_string(),
                    input.name
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates and accepts user-submitted work with immutable intent atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, scope ancestry or seat membership is
    /// invalid, or any database or serialization operation fails.
    pub fn create_work(&self, input: CreateWorkInput) -> Result<(), StoreError> {
        self.create_work_inner(input)
    }

    fn create_work_inner(&self, input: CreateWorkInput) -> Result<(), StoreError> {
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_create_work(&transaction, &input)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates a project-scoped task atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the project is missing, the seat is not a member, or persistence fails.
    pub fn create_task(
        &self,
        _command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: &str,
        owner: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::ProjectNotFound);
            }
            validate_seat_membership(&transaction, project, owner)?;
            transaction.execute(
                "INSERT INTO tasks(id,project_id,title,accepted_at,owner,work_order) VALUES(?1,?2,?3,?4,?5,(SELECT COALESCE(MAX(work_order),-1)+1 FROM tasks WHERE project_id=?2))",
                params![
                    task.to_string(),
                    project.to_string(),
                    title,
                    None::<String>,
                    owner.to_string()
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates a project-scoped task and its exact input pin in one
    /// transaction. The artifact itself must already be durable and is verified by Runtime before
    /// this method is called.
    ///
    /// # Errors
    ///
    /// Returns an error if the task ID already exists, the project or artifact scope is invalid,
    /// or any database or serialization operation fails.
    pub fn create_task_with_input(&self, input: CreateTaskWithInput) -> Result<(), StoreError> {
        let CreateTaskWithInput {
            project,
            task,
            title,
            owner,
            input,
        } = input;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_task_input_artifact(project, &input)?;
            validate_project_exists(&transaction, project)?;
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            validate_scope_parents(&transaction, &scope)?;
            validate_seat_membership(&transaction, project, owner)?;
            transaction.execute(
                "INSERT INTO tasks(id,project_id,title,accepted_at,owner,execution_input_revision,execution_input_json,work_order)
                 VALUES(?1,?2,?3,?4,?5,1,?6,(SELECT COALESCE(MAX(work_order),-1)+1 FROM tasks WHERE project_id=?2))",
                params![task.to_string(), project.to_string(), title, None::<String>,
                    owner.to_string(), serde_json::to_string(&input)?],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns the durable input artifact pinned to a task in the requested project.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::TaskNotFound`] or [`StoreError::ProjectNotFound`] when the task is
    /// absent or belongs to another project, and a database or decoding error on corrupt state.
    pub fn task_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<ArtifactRef>, StoreError> {
        self.with_connection(|connection| {
            let task_project: Option<String> = connection
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let task_project = task_project.ok_or(StoreError::TaskNotFound)?;
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let artifact: Option<String> = connection
                .query_row(
                    "SELECT execution_input_json FROM tasks WHERE id=?1 AND project_id=?2",
                    params![task.to_string(), project.to_string()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
            artifact
                .map(|artifact| serde_json::from_str(&artifact).map_err(StoreError::from))
                .transpose()
        })
    }

    /// Returns the revisioned input pin for a persisted task.
    ///
    /// # Errors
    /// Returns [`StoreError::TaskNotFound`] or [`StoreError::ProjectNotFound`] when the task is
    /// absent or belongs to another project, and a database or decoding error on corrupt state.
    pub fn task_execution_input_pin(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<hull_core::WorkExecutionInputPin>, StoreError> {
        self.with_connection(|connection| {
            let task_project: Option<String> = connection
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let task_project = task_project.ok_or(StoreError::TaskNotFound)?;
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let input: Option<(i64, String)> = connection
                .query_row(
                    "SELECT execution_input_revision,execution_input_json FROM tasks WHERE id=?1 AND project_id=?2 AND execution_input_json IS NOT NULL",
                    params![task.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            input
                .map(|(revision, artifact)| {
                    Ok(hull_core::WorkExecutionInputPin {
                        revision: u64::try_from(revision)
                            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        artifact: serde_json::from_str(&artifact)?,
                    })
                })
                .transpose()
        })
    }
}

pub(super) fn validate_task_input_artifact(
    project: ProjectId,
    input: &ArtifactRef,
) -> Result<(), StoreError> {
    let artifact_path = input.path.as_str();
    let project_namespace = project.to_string();
    if artifact_path
        .split_once('/')
        .is_none_or(|(namespace, relative)| namespace != project_namespace || relative.is_empty())
        || input
            .media_type
            .as_deref()
            .is_some_and(|media_type| media_type != "application/json")
    {
        return Err(StoreError::InvalidWorkExecutionInput);
    }
    Ok(())
}
