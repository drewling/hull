use super::{
    Actor, CreateWorkInput, Message, ProjectId, RunId, SeatId, Store, StoreError, TaskId, parse_id,
    validate_project_exists, validate_scope_parents, validate_seat_membership,
};
use hull_core::{CreateMissionInput, CreateSliceInput, MissionId, Scope, SliceId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// Input for atomically creating a task and the messages its seat starts from.
pub struct CreateTaskWithInput {
    pub project: ProjectId,
    pub task: TaskId,
    pub title: String,
    pub owner: SeatId,
    pub input: Vec<Message>,
}

/// Takes the seat's held creation brief, once, for its first task's input.
fn take_first_brief(
    transaction: &rusqlite::Transaction<'_>,
    seat: SeatId,
) -> Result<Option<String>, StoreError> {
    let brief: Option<String> = transaction
        .query_row(
            "SELECT first_brief FROM seats WHERE id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if brief.is_some() {
        transaction.execute(
            "UPDATE seats SET first_brief=NULL WHERE id=?1",
            [seat.to_string()],
        )?;
    }
    Ok(brief)
}

/// The task input for `seat`, led by its held brief when this is its first task.
fn first_task_input(
    transaction: &rusqlite::Transaction<'_>,
    seat: SeatId,
    messages: &[Message],
) -> Result<String, StoreError> {
    match take_first_brief(transaction, seat)? {
        Some(brief) if matches!(messages, [message] if message.role() == hull_core::Role::User) => {
            let message = &messages[0];
            let mut content = vec![hull_core::ContentBlock::Text { text: brief }];
            content.extend_from_slice(message.content());
            let mut message = Message::new(message.id(), message.role(), content);
            if let Some(label) = messages[0].sender_label() {
                message = message.with_sender_label(label.to_owned());
            }
            if let Some(display) = messages[0].display_text() {
                message = message.with_display_text(display.to_owned());
            }
            if let Some(context) = messages[0].path_context() {
                message = message.with_path_context(context.clone());
            }
            task_input_json(&[message])
        }
        Some(brief) => task_input_json(
            &[
                &[Message::from_text(hull_core::Role::User, brief)][..],
                messages,
            ]
            .concat(),
        ),
        None => task_input_json(messages),
    }
}

pub(super) fn persist_create_work(
    transaction: &rusqlite::Transaction<'_>,
    input: &CreateWorkInput,
    delivery_requested: bool,
) -> Result<(), StoreError> {
    validate_scope_parents(transaction, &input.scope)?;
    validate_seat_membership(transaction, input.scope.project(), input.owner)?;
    let task_input = first_task_input(transaction, input.owner, &input.input)?;
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title,accepted_at,delivery_requested,owner,mission_id,slice_id,outcome,done_condition,input_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            input.task.to_string(),
            input.scope.project().to_string(),
            input.title,
            None::<String>,
            delivery_requested,
            input.owner.to_string(),
            input.scope.mission().map(|id| id.to_string()),
            input.scope.slice().map(|id| id.to_string()),
            input.outcome,
            input.done_condition,
            task_input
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
            } else {
                validate_project_exists(&transaction, input.project)?;
            }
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

    /// Resolves the mission, and slice, an assignment names inside `project`: a slice implies its
    /// mission. `None` when either is missing, belongs to another project, or does not match.
    ///
    /// # Errors
    /// Returns an error if the database read fails.
    pub fn delegation_scope(
        &self,
        project: ProjectId,
        mission: Option<MissionId>,
        slice: Option<SliceId>,
    ) -> Result<Option<(MissionId, Option<SliceId>)>, StoreError> {
        self.with_connection(|connection| {
            let mission = match slice {
                Some(slice) => connection
                    .query_row(
                        "SELECT mission_id FROM slices WHERE project_id=?1 AND retired=0 AND id=?2",
                        params![project.to_string(), slice.to_string()],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                    .map(|found| parse_id::<MissionId>(&found))
                    .transpose()?
                    .filter(|found| mission.is_none_or(|named| named == *found)),
                None => mission.filter(|named| {
                    connection
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM missions WHERE project_id=?1 AND retired=0 AND id=?2)",
                            params![project.to_string(), named.to_string()],
                            |row| row.get(0),
                        )
                        .unwrap_or(false)
                }),
            };
            Ok(mission.map(|mission| (mission, slice)))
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
            let mission = input
                .parent
                .mission()
                .ok_or(StoreError::Work(crate::WorkErrorKind::MissionNotFound))?;
            if input.parent.slice().is_some() {
                return Err(StoreError::Work(crate::WorkErrorKind::MissionNotFound));
            }
            if let Some((run, seat)) = run_owner {
                super::team_composition::validate_seat_mutation(
                    &transaction,
                    input.parent.project(),
                    Actor::Seat(seat),
                    Some((run, seat)),
                )?;
            } else {
                validate_project_exists(&transaction, input.parent.project())?;
            }
            crate::work_validation::validate_scope_mission_and_slice(
                &transaction,
                &input.parent,
                false,
            )?;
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
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_create_work(&transaction, &input, false)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates work directly requested by the user, making its result eligible for Delivered.
    pub fn create_user_requested_work(&self, input: CreateWorkInput) -> Result<(), StoreError> {
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_create_work(&transaction, &input, true)?;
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
        project: ProjectId,
        task: TaskId,
        title: &str,
        owner: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_exists(&transaction, project)?;
            validate_seat_membership(&transaction, project, owner)?;
            transaction.execute(
                "INSERT INTO tasks(id,project_id,title,accepted_at,owner) VALUES(?1,?2,?3,?4,?5)",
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

    /// Creates a project-scoped task and the exact messages its seat starts from in one
    /// transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the task ID already exists, the project or input is invalid, or
    /// persistence fails.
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
            validate_project_exists(&transaction, project)?;
            validate_seat_membership(&transaction, project, owner)?;
            let input = first_task_input(&transaction, owner, &input)?;
            transaction.execute(
                "INSERT INTO tasks(id,project_id,title,accepted_at,owner,input_json)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    task.to_string(),
                    project.to_string(),
                    title,
                    None::<String>,
                    owner.to_string(),
                    input
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Returns the messages saved with a task in the requested project.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Work(crate::WorkErrorKind::TaskNotFound)`] or [`StoreError::Project(crate::ProjectErrorKind::NotFound)`] when the task is
    /// absent or belongs to another project, and a database or decoding error on corrupt state.
    pub fn task_input(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<Vec<Message>>, StoreError> {
        self.task_input_and_scope(project, task)
            .map(|(_, input)| input)
    }

    /// Returns a task's saved input and its durable scope from one read.
    ///
    /// # Errors
    /// Returns a missing-task or wrong-project error, or a database or decoding error on corrupt
    /// state.
    pub fn task_input_and_scope(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<(Scope, Option<Vec<Message>>), StoreError> {
        self.with_connection(|connection| {
            let (task_project, mission, slice, input): (
                String,
                Option<String>,
                Option<String>,
                Option<String>,
            ) = connection
                .query_row(
                    "SELECT project_id,mission_id,slice_id,input_json FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?
                .ok_or(StoreError::Work(crate::WorkErrorKind::TaskNotFound))?;
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            let scope = Scope::new(
                project,
                mission.as_deref().map(parse_id).transpose()?,
                slice.as_deref().map(parse_id).transpose()?,
            )
            .map_err(|source| {
                StoreError::caused(
                    StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                    source,
                )
            })?;
            let input = input
                .map(|input| serde_json::from_str(&input).map_err(StoreError::from))
                .transpose()?;
            Ok((scope, input))
        })
    }
}

/// The largest saved task input, matching the largest project file a seat may write.
const MAX_TASK_INPUT_BYTES: usize = 1_048_576;

/// Encodes the messages a task's seat starts from, rejecting empty or oversized input.
pub(super) fn task_input_json(messages: &[Message]) -> Result<String, StoreError> {
    let json = serde_json::to_string(messages)?;
    if messages.is_empty() || messages.len() > 128 || json.len() > MAX_TASK_INPUT_BYTES {
        return Err(StoreError::Work(
            crate::WorkErrorKind::InvalidExecutionInput,
        ));
    }
    Ok(json)
}
