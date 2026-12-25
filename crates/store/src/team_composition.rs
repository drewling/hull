use super::valid_team_text;
use super::{
    Actor, ProjectId, RunId, SeatId, Store, StoreError, Timestamp, timestamp_text,
    validate_seat_membership,
};
use crate::{ObjectUse, TeamObjectRemoval};
use hull_core::{
    CreatePodInput, Message, MissionId, RenamePodInput, RenameSeatInput, SetSeatPodInput, TaskId,
    TeamObject,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

impl Store {
    /// Renames a project seat atomically.
    ///
    /// # Errors
    /// Returns an error when the seat is outside the project, the name is invalid, or persistence
    /// fails.
    pub fn rename_seat(&self, input: RenameSeatInput) -> Result<(), StoreError> {
        self.rename_seat_inner(input, None)
    }

    /// Renames a seat for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if the run owner is invalid, the requested seat is
    /// outside the project, the name is invalid, or persistence fails.
    pub fn rename_seat_for_run_owner(
        &self,
        input: RenameSeatInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.rename_seat_inner(input, Some((run, seat)))
    }

    fn rename_seat_inner(
        &self,
        input: RenameSeatInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if input.name.trim().is_empty() || input.name.chars().any(char::is_control) {
                return Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
                    crate::SeatInputKind::Name,
                )));
            }
            let project_id = input.project.to_string();
            let seat_id = input.seat.to_string();
            let current_name: Option<String> = transaction
                .query_row(
                    "SELECT name FROM seats WHERE id=?1 AND project_id=?2",
                    params![seat_id, project_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current_name) = current_name else {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            };
            if current_name == input.name {
                transaction.commit()?;
                return Ok(());
            }
            crate::project_work::roster::ensure_unique_seat_name(
                &transaction,
                input.project,
                &input.name,
                input.seat,
            )?;
            let name = input.name;
            transaction.execute(
                "UPDATE seats SET name=?1 WHERE id=?2",
                params![name, seat_id],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Creates a named pod in one project atomically.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid or duplicate pod name/ID, a missing project, or
    /// persistence failure.
    pub fn create_pod(&self, input: CreatePodInput) -> Result<(), StoreError> {
        self.create_pod_inner(input, None)
    }

    /// Creates a pod for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or project membership is invalid, or the command fails.
    pub fn create_pod_for_run_owner(
        &self,
        input: CreatePodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.create_pod_inner(input, Some((run, seat)))
    }

    fn create_pod_inner(
        &self,
        input: CreatePodInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            if !valid_team_text(&input.name) {
                return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                    crate::PodErrorKind::InvalidName,
                )));
            }
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [input.project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            let (pod_exists, same_name): (bool, bool) = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE id=?1),
                        EXISTS(SELECT 1 FROM pods WHERE project_id=?2 AND name=?3)",
                params![input.pod.to_string(), input.project.to_string(), input.name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if pod_exists {
                return Err(StoreError::Command(crate::CommandErrorKind::Conflict(
                    "pod ID already exists",
                )));
            }
            if same_name {
                return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                    crate::PodErrorKind::NameAlreadyExists,
                )));
            }
            let name = input.name;
            transaction.execute(
                "INSERT INTO pods(id,project_id,name,created_at) VALUES (?1,?2,?3,?4)",
                params![
                    input.pod.to_string(),
                    input.project.to_string(),
                    name,
                    timestamp_text(created_at),
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Renames a pod for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or project membership is invalid, or the command fails.
    pub fn rename_pod_for_run_owner(
        &self,
        input: RenamePodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, Some((run, seat)))?;
            if !valid_team_text(&input.name) {
                return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                    crate::PodErrorKind::InvalidName,
                )));
            }
            let project_id = input.project.to_string();
            let pod_id = input.pod.to_string();
            let current_name: Option<String> = transaction
                .query_row(
                    "SELECT name FROM pods WHERE id=?1 AND project_id=?2",
                    params![pod_id, project_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current_name) = current_name else {
                return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                    crate::PodErrorKind::NotFound,
                )));
            };
            if current_name == input.name {
                transaction.commit()?;
                return Ok(());
            }
            let same_name: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pods WHERE project_id=?1 AND name=?2 AND id<>?3)",
                params![project_id, input.name, pod_id],
                |row| row.get(0),
            )?;
            if same_name {
                return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                    crate::PodErrorKind::NameAlreadyExists,
                )));
            }
            let name = input.name;
            transaction.execute("UPDATE pods SET name=?1 WHERE id=?2", params![name, pod_id])?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Removes an idle project seat for any live run owner.
    ///
    /// The seat's pending work is cancelled and its pending wakes, queued messages, questions and
    /// routines go with it, so nothing wakes it again. Other seats' questions that only mattered
    /// while it was on the team are withdrawn and returned. Runs, transcripts and usage stay as history.
    ///
    /// # Errors
    /// Returns an error if the run owner is invalid, the seat is outside the project, is the
    /// project lead or the caller, has a running run, or persistence fails.
    pub fn remove_seat_for_run_owner(
        &self,
        project: ProjectId,
        seat: SeatId,
        run: RunId,
        owner: SeatId,
        has_background_work: impl FnOnce() -> bool,
    ) -> Result<Vec<crate::WithdrawnQuestion>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, project, Actor::Seat(owner), Some((run, owner)))?;
            let (project_id, seat_id) = (project.to_string(), seat.to_string());
            let (member, lead, running): (bool, bool, bool) = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?2 AND project_id=?1),
                        EXISTS(SELECT 1 FROM projects WHERE id=?1 AND lead_seat_id=?2),
                        EXISTS(SELECT 1 FROM runs WHERE seat_id=?2 AND state='running')",
                params![project_id, seat_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if !member {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            }
            if lead || seat == owner {
                return Err(StoreError::Team(crate::TeamErrorKind::LeadSeatRemoval));
            }
            // Admission and run completion cannot cross this transaction while we check detached work.
            if running || has_background_work() {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatRunning));
            }
            let mut statement = transaction.prepare(
                "SELECT p.id,p.from_name,p.text,p.display_text,t.id,t.input_json FROM pending_messages p JOIN tasks t ON t.id=p.task_id
                 WHERE p.from_seat=?1 AND p.message_json IS NULL AND p.claimed_run IS NULL",
            )?;
            let rows = statement.query_map([&seat_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })?;
            let mut queued = Vec::new();
            for row in rows {
                queued.push(row?);
            }
            drop(statement);
            for (message_id, name, text, display, task, input) in queued {
                let (Some(name), Some(input)) = (name, input) else {
                    continue;
                };
                let message_id = crate::parse_id(&message_id)?;
                let name = crate::seat_view::escape_c0_and_del(&name);
                let mut input: Vec<Message> = serde_json::from_str(&input)?;
                let Some(position) = input.iter().position(|message| message.id() == message_id)
                else {
                    continue;
                };
                let original = &input[position];
                let mut content = original.content().to_vec();
                let Some(hull_core::ContentBlock::Text { text: message_text }) = content.last_mut()
                else {
                    continue;
                };
                *message_text = format!("Message from {name} (removed):\n\n{text}");
                let mut message = Message::new(message_id, original.role(), content)
                    .with_sender_label(format!("{name} (removed)"));
                if let Some(display) = display.or_else(|| original.display_text().map(str::to_owned)) {
                    message = message.with_display_text(display);
                }
                input[position] = message;
                transaction.execute(
                    "UPDATE tasks SET input_json=?2 WHERE id=?1",
                    params![task, crate::work_creation::task_input_json(&input)?],
                )?;
            }
            delete_routines(&transaction, project, |routine| routine.target == seat)?;
            transaction.execute(
                "DELETE FROM wake_intents WHERE (target_seat=?1 AND state='pending')
                    OR decision_id IN (SELECT decision_id FROM decisions WHERE requester_seat_id=?1)",
                [&seat_id],
            )?;
            // Away briefings expect every activity row's decision or task to still be current, so
            // the removed seat's questions and dropped work leave the activity log with it.
            transaction.execute(
                "DELETE FROM activity WHERE project_id=?1 AND ref_id IN (
                    SELECT decision_id FROM decisions WHERE requester_seat_id=?2
                    UNION SELECT id FROM tasks WHERE project_id=?1 AND owner=?2 AND state='pending')",
                params![project_id, seat_id],
            )?;
            transaction.execute("DELETE FROM decisions WHERE requester_seat_id=?1", [&seat_id])?;
            let withdrawn = self.withdraw_about_seat(&transaction, seat, Actor::Seat(owner))?;
            transaction.execute(
                "UPDATE tasks SET state='cancelled',revision=revision+1 WHERE project_id=?1 AND owner=?2 AND state='pending'",
                params![project_id, seat_id],
            )?;
            transaction.execute("UPDATE activity SET seat_id=NULL WHERE seat_id=?1", [&seat_id])?;
            transaction.execute(
                "DELETE FROM portable_definition_sources WHERE project_id=?1 AND entity_kind='seat' AND entity_id=?2",
                params![project_id, seat_id],
            )?;
            transaction.execute("DELETE FROM seats WHERE id=?1", [&seat_id])?;
            transaction.commit()?;
            Ok(withdrawn)
        })
    }

    /// Deletes unused objects and retires finished scopes, keeping their work and decision links.
    ///
    /// # Errors
    /// Rejects invalid ownership, missing objects, active dependencies and persistence errors.
    pub fn remove_team_object(
        &self,
        project: ProjectId,
        object: TeamObject,
        run: RunId,
        owner: SeatId,
    ) -> Result<TeamObjectRemoval, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(
                &transaction,
                project,
                Actor::Seat(owner),
                Some((run, owner)),
            )?;
            let removal = remove_object(&transaction, project, object)?;
            transaction.commit()?;
            Ok(removal)
        })
    }

    /// The mission's unfinished tasks that a seat asked for from outside it, each with its owner.
    ///
    /// # Errors
    /// Returns an error if the read fails or a stored ID is malformed.
    pub fn mission_requests_from_outside(
        &self,
        project: ProjectId,
        mission: MissionId,
    ) -> Result<Vec<(TaskId, SeatId)>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT task.id,task.owner FROM tasks task
                 LEFT JOIN tasks origin ON origin.id=task.origin_task
                 LEFT JOIN runs source ON source.id=task.requester_run
                 LEFT JOIN tasks sending ON sending.id=source.task_id
                 WHERE task.project_id=?1 AND task.mission_id=?2 AND task.state='pending'
                   AND task.requester_seat<>task.owner AND task.reply_message_id IS NULL
                   AND task.needs_no_answer=0 AND task.outcome IS NOT NULL
                   AND CASE WHEN origin.id IS NULL THEN sending.mission_id
                       ELSE origin.mission_id END IS NOT ?2",
            )?;
            let rows = statement.query_map([project.to_string(), mission.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.map(|row| {
                let (task, owner) = row?;
                Ok((crate::parse_id(&task)?, crate::parse_id(&owner)?))
            })
            .collect()
        })
    }

    /// The user's delete: the mission's unfinished tasks, their queued messages and wakes, its open
    /// questions and its routines go with it. Finished results and chats stay, as they do when an
    /// agent removes a mission.
    ///
    /// # Errors
    /// Returns an error if the mission is gone, one of its runs is still going, or persistence fails.
    pub fn delete_mission(
        &self,
        project: ProjectId,
        mission: MissionId,
    ) -> Result<TeamObjectRemoval, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            crate::work_validation::validate_active_project(&transaction, project)?;
            let ids = [project.to_string(), mission.to_string()];
            let questions = {
                let mut statement = transaction.prepare(
                    "SELECT * FROM decisions WHERE project_id=?1 AND mission_id=?2 AND state='open'",
                )?;
                let mut rows = statement.query(rusqlite::params_from_iter(&ids))?;
                let mut questions = Vec::new();
                while let Some(row) = rows.next()? {
                    questions.push(crate::decision::read_decision_snapshot(row)?);
                }
                questions
            };
            for question in &questions {
                self.withdraw_in(&transaction, question, Actor::User, "Mission deleted")?;
            }
            let unfinished = "SELECT id FROM tasks WHERE project_id=?1 AND mission_id=?2
                AND state='pending'
                AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=tasks.id AND state='running')";
            transaction.execute(
                &format!("DELETE FROM pending_messages WHERE is_notice=0 AND task_id IN ({unfinished})"),
                rusqlite::params_from_iter(&ids),
            )?;
            transaction.execute(
                &format!("UPDATE wake_intents SET last_failure='cancelled', stop_reason='cancelled', revision=revision+1
                    WHERE state='pending' AND stop_reason IS NULL AND task_id IN ({unfinished})"),
                rusqlite::params_from_iter(&ids),
            )?;
            transaction.execute(
                &format!("UPDATE tasks SET state='cancelled', revision=revision+1 WHERE id IN ({unfinished})"),
                rusqlite::params_from_iter(&ids),
            )?;
            delete_routines(&transaction, project, |routine| {
                routine.scope.mission() == Some(mission)
            })?;
            let removal = remove_object(&transaction, project, TeamObject::Mission(mission))?;
            transaction.commit()?;
            Ok(removal)
        })
    }

    /// Assigns or moves a seat to a project-local pod; None places it in Ungrouped.
    ///
    /// # Errors
    ///
    /// Returns an error when the seat or pod is outside the project, or persistence fails.
    pub fn set_seat_pod(&self, input: SetSeatPodInput) -> Result<(), StoreError> {
        self.set_seat_pod_inner(input, None)
    }

    /// Assigns a seat for a verified project run owner.
    ///
    /// # Errors
    /// Returns an error if run ownership or project membership is invalid, or the command fails.
    pub fn set_seat_pod_for_run_owner(
        &self,
        input: SetSeatPodInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<(), StoreError> {
        self.set_seat_pod_inner(input, Some((run, seat)))
    }

    fn set_seat_pod_inner(
        &self,
        input: SetSeatPodInput,
        run_owner: Option<(RunId, SeatId)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_seat_mutation(&transaction, input.project, input.actor, run_owner)?;
            if run_owner.is_none()
                && let Actor::Seat(actor_seat) = input.actor
            {
                validate_seat_membership(&transaction, input.project, actor_seat)?;
            }
            let project_id = input.project.to_string();
            let seat: Option<(String, Option<String>)> = transaction
                .query_row(
                    "SELECT project_id,pod_id FROM seats WHERE id=?1",
                    [input.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((seat_project, current_pod)) = seat else {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            };
            if seat_project != project_id {
                return Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound));
            }
            if let Some(pod) = input.pod {
                let pod_project: Option<String> = transaction
                    .query_row(
                        "SELECT project_id FROM pods WHERE id=?1",
                        [pod.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if pod_project.as_deref() != Some(project_id.as_str()) {
                    return Err(StoreError::Team(crate::TeamErrorKind::Pod(
                        crate::PodErrorKind::NotFound,
                    )));
                }
            }
            let new_pod = input.pod.map(|pod| pod.to_string());
            if current_pod == new_pod {
                transaction.commit()?;
                return Ok(());
            }
            transaction.execute(
                "UPDATE seats SET pod_id=?1 WHERE id=?2",
                params![new_pod, input.seat.to_string()],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}

pub(super) fn validate_seat_mutation(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    actor: Actor,
    run_owner: Option<(RunId, SeatId)>,
) -> Result<(), StoreError> {
    let Some((run, seat)) = run_owner else {
        return Ok(());
    };
    if actor != Actor::Seat(seat) {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    super::runs::validate_live_run_owner(transaction, run, seat)?;
    super::seat_view::ensure_project_active(transaction, project)
}

fn remove_object(
    transaction: &Transaction<'_>,
    project: ProjectId,
    object: TeamObject,
) -> Result<TeamObjectRemoval, StoreError> {
    let project_id = project.to_string();
    let count = |sql: &str, id: &str| -> Result<u32, StoreError> {
        Ok(transaction.query_row(sql, params![project_id, id], |row| row.get(0))?)
    };
    let (id, table, kind, missing) = match object {
        TeamObject::Pod(id) => (
            id.to_string(),
            "pods",
            None,
            StoreError::Team(crate::TeamErrorKind::Pod(crate::PodErrorKind::NotFound)),
        ),
        TeamObject::Mission(id) => (
            id.to_string(),
            "missions",
            Some("mission"),
            StoreError::Work(crate::WorkErrorKind::MissionNotFound),
        ),
        TeamObject::Slice(id) => (
            id.to_string(),
            "slices",
            Some("slice"),
            StoreError::Work(crate::WorkErrorKind::SliceNotFound),
        ),
    };
    let active = if kind.is_some() { " AND retired=0" } else { "" };
    if count(
        &format!("SELECT COUNT(*) FROM {table} WHERE project_id=?1 AND id=?2{active}"),
        &id,
    )? == 0
    {
        return Err(missing);
    }
    let mut usage = ObjectUse::default();
    let mut history = false;
    if let Some(kind) = kind {
        if kind == "mission" {
            history = count(
                "SELECT COUNT(*) FROM slices WHERE project_id=?1 AND mission_id=?2 AND retired=1",
                &id,
            )? > 0;
        }
        let scope = format!("project_id=?1 AND {kind}_id=?2");
        usage.tasks = count(
            &format!(
                "SELECT COUNT(*) FROM tasks WHERE {scope} AND (state='pending' OR EXISTS(SELECT 1 FROM runs WHERE task_id=tasks.id AND state='running'))"
            ),
            &id,
        )?;
        usage.decisions = count(
            &format!("SELECT COUNT(*) FROM decisions WHERE {scope} AND state='open'"),
            &id,
        )?;
        history |= count(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE {scope} UNION ALL SELECT 1 FROM decisions WHERE {scope})"
            ),
            &id,
        )? > 0;
        let mut routines = transaction.prepare(
            "SELECT definition_json FROM routines WHERE project_id=?1 AND deleted_at IS NULL",
        )?;
        for row in routines.query_map([&project_id], |row| row.get::<_, String>(0))? {
            let routine: hull_core::RoutineDefinition = serde_json::from_str(&row?)?;
            if match object {
                TeamObject::Mission(id) => routine.scope.mission() == Some(id),
                TeamObject::Slice(id) => routine.scope.slice() == Some(id),
                TeamObject::Pod(_) => false,
            } {
                usage.routines += 1;
            }
        }
    }
    if usage != ObjectUse::default() {
        return Err(StoreError::Team(crate::TeamErrorKind::ObjectInUse(usage)));
    }
    if let Some(kind) = kind {
        if kind == "mission" {
            let mut slices = transaction.prepare(
                "SELECT id,EXISTS(SELECT 1 FROM tasks WHERE project_id=?1 AND slice_id=slices.id UNION ALL SELECT 1 FROM decisions WHERE project_id=?1 AND slice_id=slices.id) FROM slices WHERE project_id=?1 AND mission_id=?2 AND retired=0",
            )?;
            let rows = slices.query_map(params![project_id, id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
            })?;
            let mut finished_slices = Vec::new();
            for row in rows {
                finished_slices.push(row?);
            }
            drop(slices);
            for (slice, has_history) in finished_slices {
                transaction.execute(
                    "DELETE FROM portable_definition_sources WHERE project_id=?1 AND entity_kind='slice' AND entity_id=?2",
                    params![project_id, slice],
                )?;
                if has_history {
                    transaction.execute("UPDATE slices SET retired=1 WHERE id=?1", [&slice])?;
                    history = true;
                } else {
                    transaction.execute("DELETE FROM slices WHERE id=?1", [&slice])?;
                }
            }
        }
        transaction.execute(
            "DELETE FROM portable_definition_sources WHERE project_id=?1 AND entity_kind=?2 AND entity_id=?3",
            params![project_id, kind, id],
        )?;
    } else {
        transaction.execute(
            "UPDATE seats SET pod_id=NULL WHERE project_id=?1 AND pod_id=?2",
            params![project_id, id],
        )?;
    }
    let removal = if history {
        transaction.execute(&format!("UPDATE {table} SET retired=1 WHERE id=?1"), [&id])?;
        TeamObjectRemoval::Retired
    } else {
        transaction.execute(&format!("DELETE FROM {table} WHERE id=?1"), [&id])?;
        TeamObjectRemoval::Deleted
    };
    Ok(removal)
}

fn delete_routines(
    transaction: &Transaction<'_>,
    project: ProjectId,
    targets: impl Fn(&hull_core::RoutineDefinition) -> bool,
) -> Result<(), StoreError> {
    let project_id = project.to_string();
    let mut statement = transaction.prepare(
        "SELECT routine_id,definition_json FROM routines WHERE project_id=?1 AND deleted_at IS NULL",
    )?;
    let rows = statement.query_map([&project_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let now = timestamp_text(Timestamp::now());
    for row in rows.collect::<Result<Vec<_>, _>>()? {
        let (routine, definition) = row;
        if targets(&serde_json::from_str(&definition)?) {
            transaction.execute(
                "UPDATE routines SET deleted_at=?3,updated_at=?3 WHERE project_id=?1 AND routine_id=?2",
                params![project_id, routine, now],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
