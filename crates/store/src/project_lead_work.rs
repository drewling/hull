use super::{
    AggregateId, CommitReceipt, CreateWorkInput, DomainEvent, OwnerFence, ProjectId, RunId, Store,
    StoreError, append_event, load_run_context, payload_hash, project_lead, replay_receipt,
    save_receipt, validate_run_owner_fence, validate_scope_parents, validate_seat_membership,
};
use hull_core::{ArtifactRef, ContentHash, WakeId};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// A lead-authored work assignment whose intent and initial queue item are committed together.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateProjectLeadWorkInput {
    pub work: CreateWorkInput,
    pub execution_input: ArtifactRef,
    pub run: RunId,
    pub fence: OwnerFence,
    pub wake: WakeId,
}

/// Host-requested work pinned to the exact persisted user turn that authorized it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateHostDelegatedProjectLeadWorkInput {
    /// The command ID is also the persisted host-conversation source turn.
    pub work: CreateWorkInput,
    pub source_user_text: String,
    pub project_name: String,
    pub execution_input: ArtifactRef,
    pub wake: WakeId,
}

/// Returns whether the current message uses a supported direct delegation request form.
///
/// This is a conservative lexical gate, not a general natural-language intent classifier. It
/// requires request detail after the action and rejects negated or conditional tails.
#[must_use]
pub fn host_delegation_request_is_explicit(source_user_text: &str) -> bool {
    let words: Vec<_> = source_user_text
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let starts_with = |phrase: &[&str]| {
        words
            .iter()
            .map(String::as_str)
            .take(phrase.len())
            .eq(phrase.iter().copied())
    };
    let is_direct_request = starts_with(&["delegate"])
        || starts_with(&["please", "delegate"])
        || starts_with(&["kindly", "delegate"])
        || starts_with(&["can", "you", "delegate"])
        || starts_with(&["could", "you", "delegate"])
        || starts_with(&["would", "you", "delegate"])
        || starts_with(&["will", "you", "delegate"])
        || starts_with(&["i", "want", "you", "to", "delegate"])
        || starts_with(&["i", "need", "you", "to", "delegate"])
        || starts_with(&["i", "would", "like", "you", "to", "delegate"]);
    let Some(delegation_index) = words.iter().position(|word| word == "delegate") else {
        return false;
    };
    let request_tail = &words[delegation_index + 1..];
    let negated_or_conditional = request_tail.iter().any(|word| {
        matches!(
            word.as_str(),
            "no" | "none"
                | "nothing"
                | "not"
                | "never"
                | "zero"
                | "cannot"
                | "if"
                | "unless"
                | "maybe"
                | "perhaps"
                | "whether"
        )
    }) || request_tail.windows(2).any(|pair| {
        matches!(
            (pair[0].as_str(), pair[1].as_str()),
            ("don" | "can", "t")
                | ("do", "not")
                | ("never", "mind")
                | ("forget" | "scratch" | "cancel", "that")
        )
    });
    is_direct_request && !request_tail.is_empty() && !negated_or_conditional
}

impl Store {
    /// Resolves an exact host-delegation receipt before Runtime writes its immutable input artifact.
    ///
    /// The mutation method repeats this receipt check and all authorization checks in its write
    /// transaction. The source turn may already be completed on an identical replay.
    ///
    /// # Errors
    /// Returns a payload conflict or persistence error when the command ID was used differently.
    pub fn host_project_lead_work_receipt(
        &self,
        input: &CreateHostDelegatedProjectLeadWorkInput,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let hash = host_project_lead_work_payload_hash(input)?;
        self.with_connection(|connection| replay_receipt(connection, input.work.command_id, &hash))
    }

    /// Creates user-attributed lead work only from its matching pending host turn.
    ///
    /// The pending turn text and hash, unique literal active-project-name match, project lead, and
    /// lead membership are rechecked atomically with the task, pinned input, receipt, events, and
    /// wake intent. No seat or project identity supplied by a model is trusted.
    ///
    /// # Errors
    /// Returns an error for a missing, altered, or settled source turn, an ambiguous/stale project
    /// name, unavailable lead, invalid scope/input, conflicting replay, or persistence failure.
    pub fn create_host_project_lead_work(
        &self,
        input: &CreateHostDelegatedProjectLeadWorkInput,
    ) -> Result<CommitReceipt, StoreError> {
        let work = &input.work;
        let artifact = &input.execution_input;
        let hash = host_project_lead_work_payload_hash(input)?;
        if input.source_user_text.is_empty()
            || work.scope.project().to_string()
                != artifact.path.as_str().split('/').next().unwrap_or("")
            || artifact
                .media_type
                .as_deref()
                .is_some_and(|media_type| media_type != "application/json")
            || !host_delegation_request_is_explicit(&input.source_user_text)
        {
            return Err(StoreError::InvalidWorkExecutionInput);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, work.command_id, &hash)? {
                return Ok(receipt);
            }

            let source: Option<(String, String, String)> = transaction
                .query_row(
                    "SELECT payload_hash,user_text,state FROM host_conversation_turns WHERE command_id=?1",
                    [work.command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((source_hash, stored_text, state)) = source else {
                return Err(StoreError::InvalidTransition);
            };
            if stored_text != input.source_user_text
                || source_hash != ContentHash::sha256(stored_text.as_bytes()).to_string()
            {
                return Err(StoreError::CommandPayloadConflict);
            }
            if state != "pending" {
                return Err(StoreError::InvalidTransition);
            }

            validate_unique_active_project_match(
                &transaction,
                &input.source_user_text,
                work.scope.project(),
                &input.project_name,
            )?;
            validate_scope_parents(&transaction, &work.scope)?;
            if !project_lead::lead_matches(&transaction, work.scope.project(), work.owner)? {
                return Err(StoreError::ProjectLeadUnavailable);
            }
            validate_seat_membership(&transaction, work.scope.project(), work.owner)?;

            insert_lead_work_rows(&transaction, work, artifact, input.wake)?;
            let (first, input_cursor) = append_lead_work_events(
                &transaction,
                work,
                artifact,
                hull_core::Actor::User,
            )?;
            let receipt = CommitReceipt {
                command_id: work.command_id,
                first_cursor: Some(first),
                last_cursor: Some(input_cursor),
                task: Some(work.task),
                queue_item: Some(work.first_obligation),
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Resolves an exact lead-work receipt before Runtime writes its immutable input artifact.
    ///
    /// The mutation method repeats this receipt check inside its write transaction.
    ///
    /// # Errors
    /// Returns a payload conflict or persistence error when the command ID was used differently.
    pub fn project_lead_work_receipt(
        &self,
        input: &CreateProjectLeadWorkInput,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let hash = project_lead_work_payload_hash(input)?;
        self.with_connection(|connection| replay_receipt(connection, input.work.command_id, &hash))
    }

    /// Creates lead-delegated work and pins its authored input in one receipt-backed transaction.
    ///
    /// The active run fence and project lead designation are checked again in the write transaction,
    /// so a transfer or revocation between tool admission and this mutation cannot authorize stale work.
    ///
    /// # Errors
    /// Returns an error if the run is not the designated project's active lead, the scope or target
    /// seat is invalid, a replay conflicts, or persistence fails.
    pub fn create_project_lead_work(
        &self,
        input: &CreateProjectLeadWorkInput,
    ) -> Result<CommitReceipt, StoreError> {
        let work = &input.work;
        let artifact = &input.execution_input;
        let hash = project_lead_work_payload_hash(input)?;
        if work.scope.project().to_string()
            != artifact.path.as_str().split('/').next().unwrap_or("")
            || artifact
                .media_type
                .as_deref()
                .is_some_and(|media_type| media_type != "application/json")
        {
            return Err(StoreError::InvalidWorkExecutionInput);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, work.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_project_lead_run(&transaction, work.scope.project(), input.run, input.fence)?;
            validate_scope_parents(&transaction, &work.scope)?;
            validate_seat_membership(&transaction, work.scope.project(), work.owner)?;
            insert_lead_work_rows(&transaction, work, artifact, input.wake)?;
            let (first, input_cursor) = append_lead_work_events(
                &transaction,
                work,
                artifact,
                hull_core::Actor::Seat(input.fence.seat),
            )?;
            let receipt = CommitReceipt {
                command_id: work.command_id,
                first_cursor: Some(first),
                last_cursor: Some(input_cursor),
                task: Some(work.task),
                queue_item: Some(work.first_obligation),
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn host_project_lead_work_payload_hash(
    input: &CreateHostDelegatedProjectLeadWorkInput,
) -> Result<hull_core::ContentHash, StoreError> {
    let work = &input.work;
    payload_hash(
        "create_host_project_lead_work.v1",
        &(
            work.task,
            &work.scope,
            &work.title,
            &work.outcome,
            &work.done_condition,
            work.first_obligation,
            work.owner,
            &work.source_revision,
            &input.source_user_text,
            &input.project_name,
            &input.execution_input,
            input.wake,
        ),
    )
}

fn validate_unique_active_project_match(
    transaction: &Transaction<'_>,
    source_user_text: &str,
    expected_project: ProjectId,
    expected_name: &str,
) -> Result<(), StoreError> {
    let mut statement = transaction
        .prepare("SELECT id,name FROM projects WHERE archived_at IS NULL ORDER BY id")?;
    let mut rows = statement.query([])?;
    let mut match_found: Option<(String, String)> = None;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let name: String = row.get(1)?;
        if literal_project_name_match(source_user_text, &name) {
            if match_found.is_some() {
                return Err(StoreError::InvalidWorkExecutionInput);
            }
            match_found = Some((id, name));
        }
    }
    let Some((id, name)) = match_found else {
        return Err(StoreError::InvalidWorkExecutionInput);
    };
    if id != expected_project.to_string() || name != expected_name {
        return Err(StoreError::InvalidWorkExecutionInput);
    }
    Ok(())
}

fn literal_project_name_match(text: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    text.match_indices(name).any(|(start, matched)| {
        let end = start + matched.len();
        let left_is_boundary = text[..start]
            .chars()
            .next_back()
            .is_none_or(|character| !is_name_character(character));
        let right_is_boundary = text[end..]
            .chars()
            .next()
            .is_none_or(|character| !is_name_character(character));
        left_is_boundary && right_is_boundary
    })
}

fn is_name_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn project_lead_work_payload_hash(
    input: &CreateProjectLeadWorkInput,
) -> Result<hull_core::ContentHash, StoreError> {
    let work = &input.work;
    payload_hash(
        "create_project_lead_work.v1",
        &(
            work.task,
            &work.scope,
            &work.title,
            &work.outcome,
            &work.done_condition,
            work.first_obligation,
            work.owner,
            &work.source_revision,
            &input.execution_input,
            input.run,
            input.fence,
            input.wake,
        ),
    )
}

fn insert_lead_work_rows(
    transaction: &Transaction<'_>,
    work: &CreateWorkInput,
    artifact: &ArtifactRef,
    wake: WakeId,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
        params![
            work.task.to_string(),
            work.scope.project().to_string(),
            work.title
        ],
    )?;
    transaction.execute(
        "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
        params![
            work.first_obligation.to_string(),
            work.task.to_string(),
            work.owner.to_string()
        ],
    )?;
    transaction.execute(
        "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision) VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
        params![
            work.task.to_string(),
            work.scope.project().to_string(),
            work.scope.mission().map(|id| id.to_string()),
            work.scope.slice().map(|id| id.to_string()),
            work.outcome,
            work.done_condition,
            serde_json::to_string(&work.source_revision)?
        ],
    )?;
    transaction.execute(
        "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json) VALUES(?1,?2,1,?3)",
        params![
            work.task.to_string(),
            work.scope.project().to_string(),
            serde_json::to_string(artifact)?
        ],
    )?;
    transaction.execute(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
        params![
            wake.to_string(),
            work.scope.project().to_string(),
            work.task.to_string(),
            work.owner.to_string()
        ],
    )?;
    Ok(())
}

fn append_lead_work_events(
    transaction: &Transaction<'_>,
    work: &CreateWorkInput,
    artifact: &ArtifactRef,
    actor: hull_core::Actor,
) -> Result<(hull_core::EventCursor, hull_core::EventCursor), StoreError> {
    let first = append_event(
        transaction,
        &work.scope,
        AggregateId::Task(work.task),
        1,
        work.command_id,
        actor,
        DomainEvent::TaskCreated {
            task: work.task,
            title: work.title.clone(),
        },
    )?;
    append_event(
        transaction,
        &work.scope,
        AggregateId::QueueItem(work.first_obligation),
        1,
        work.command_id,
        actor,
        DomainEvent::QueueItemCreated {
            task: work.task,
            item: work.first_obligation,
            owner: work.owner,
            predecessor: None,
        },
    )?;
    append_event(
        transaction,
        &work.scope,
        AggregateId::Task(work.task),
        2,
        work.command_id,
        actor,
        DomainEvent::WorkIntentRecorded {
            task: work.task,
            outcome: work.outcome.clone(),
            done_condition: work.done_condition.clone(),
            source_revision: work.source_revision.clone(),
        },
    )?;
    let input_cursor = append_event(
        transaction,
        &work.scope,
        AggregateId::Task(work.task),
        3,
        work.command_id,
        actor,
        DomainEvent::WorkExecutionInputPinned {
            task: work.task,
            revision: 1,
            artifact: artifact.clone(),
        },
    )?;
    Ok((first, input_cursor))
}

fn validate_project_lead_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    run: RunId,
    fence: OwnerFence,
) -> Result<(), StoreError> {
    validate_run_owner_fence(transaction, run, fence)?;
    let context = load_run_context(transaction, run)?;
    if context.scope.project() != project
        || !project_lead::lead_matches(transaction, project, fence.seat)?
    {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        CommandId, ContentHash, ProjectRelativePath, RunContext, Scope, SeatId, SourceRevision,
        TaskId, Timestamp,
    };

    #[test]
    fn lead_delegation_pins_authored_input_and_rechecks_revocation_at_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("lead-work.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let lead = SeatId::new();
        let worker = SeatId::new();
        let lead_task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "Lead work")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        store
            .create_seat(CommandId::new(), project, worker, "Worker", "worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                lead_task,
                "Lead task",
                hull_core::QueueItemId::new(),
                lead,
            )
            .unwrap();

        let (run, fence) = start_lead_run(&store, project, lead, lead_task);

        let task = TaskId::new();
        let first_obligation = hull_core::QueueItemId::new();
        let command_id = CommandId::new();
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new(format!(
                "{project}/work-execution-inputs/{task}/input.json"
            ))
            .unwrap(),
            content_hash: ContentHash::sha256(b"authored instruction"),
            media_type: Some("application/json".into()),
        };
        let input = CreateProjectLeadWorkInput {
            work: CreateWorkInput {
                command_id,
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Review the change".into(),
                outcome: "A reviewed result".into(),
                done_condition: "Findings are recorded".into(),
                first_obligation,
                owner: worker,
                source_revision: None,
            },
            execution_input: artifact,
            run,
            fence,
            wake: hull_core::WakeId::new(),
        };
        let receipt = store.create_project_lead_work(&input).unwrap();
        assert_eq!(receipt.task, Some(task));
        assert_eq!(receipt.queue_item, Some(first_obligation));
        let wakes = store.pending_wakes(project).unwrap();
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].id, input.wake);
        assert_eq!(wakes[0].task, task);
        assert_eq!(wakes[0].target, worker);
        let snapshot = store.work_snapshot(project, task, 8).unwrap();
        assert_eq!(snapshot.obligations[0].owner, worker);
        assert_eq!(snapshot.execution_input.as_ref().unwrap().revision, 1);
        let mut conflicting_replay = input.clone();
        conflicting_replay.work.title = "Different assignment".into();
        assert!(matches!(
            store.create_project_lead_work(&conflicting_replay),
            Err(StoreError::CommandPayloadConflict)
        ));

        store
            .revoke_project_lead(CommandId::new(), project, lead)
            .unwrap();
        assert_eq!(store.create_project_lead_work(&input).unwrap(), receipt);
        let mut stale_input = input.clone();
        stale_input.work.task = TaskId::new();
        stale_input.work.first_obligation = hull_core::QueueItemId::new();
        stale_input.work.command_id = CommandId::new();
        assert!(matches!(
            store.create_project_lead_work(&stale_input),
            Err(StoreError::ProjectLeadUnavailable)
        ));

        drop(store);
        let reopened = Store::open(&database).unwrap();
        let reopened_snapshot = reopened.work_snapshot(project, task, 8).unwrap();
        assert_eq!(reopened_snapshot.title, snapshot.title);
        assert_eq!(reopened_snapshot.execution_input, snapshot.execution_input);
        assert_eq!(reopened_snapshot.obligations, snapshot.obligations);
        assert!(reopened_snapshot.cursor > snapshot.cursor);
        assert_eq!(reopened.pending_wakes(project).unwrap(), wakes);
        assert_eq!(reopened.create_project_lead_work(&input).unwrap(), receipt);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn host_delegation_is_bound_to_one_pending_turn_and_current_project_lead() {
        assert!(host_delegation_request_is_explicit(
            "Please delegate a release review to Atlas Project."
        ));
        assert!(host_delegation_request_is_explicit(
            "Could you delegate a release review to Atlas Project?"
        ));
        assert!(!host_delegation_request_is_explicit(
            "What does delegation mean for Atlas Project?"
        ));
        assert!(!host_delegation_request_is_explicit(
            "Do not delegate this release review to Atlas Project."
        ));
        assert!(!host_delegation_request_is_explicit(
            "Please delegate no work to Atlas Project."
        ));
        assert!(!host_delegation_request_is_explicit(
            "Please delegate a release review to Atlas Project, but don't do it."
        ));
        assert!(!host_delegation_request_is_explicit("Can you delegate?"));
        assert!(!host_delegation_request_is_explicit(
            "Please delegate a release review to Atlas Project only if the lead agrees."
        ));

        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("host-lead-work.sqlite3")).unwrap();
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let lead = SeatId::new();
        let other_lead = SeatId::new();
        let source_text = "Please delegate a release review to Atlas Project.";
        let command_id = CommandId::new();
        store
            .create_project(CommandId::new(), project, "Atlas Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        store
            .create_project(CommandId::new(), other_project, "Other Project")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), other_project, other_lead)
            .unwrap();
        let (turn, admitted) = store
            .begin_host_conversation_turn(command_id, source_text)
            .unwrap();
        assert!(admitted);
        assert_eq!(turn.state, super::super::HostConversationTurnState::Pending);

        let task = TaskId::new();
        let first_obligation = hull_core::QueueItemId::new();
        let input = CreateHostDelegatedProjectLeadWorkInput {
            work: CreateWorkInput {
                command_id,
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Review release readiness".into(),
                outcome: source_text.into(),
                done_condition: "Record review findings in project work.".into(),
                first_obligation,
                owner: lead,
                source_revision: None,
            },
            source_user_text: source_text.into(),
            project_name: "Atlas Project".into(),
            execution_input: ArtifactRef {
                path: ProjectRelativePath::new(format!(
                    "{project}/work-execution-inputs/{task}/input.json"
                ))
                .unwrap(),
                content_hash: ContentHash::sha256(b"Asked by Hull for Tayo"),
                media_type: Some("application/json".into()),
            },
            wake: hull_core::WakeId::new(),
        };

        let mut wrong_project = input.clone();
        wrong_project.work.scope = Scope::new(other_project, None, None).unwrap();
        wrong_project.work.owner = other_lead;
        wrong_project.project_name = "Other Project".into();
        assert!(matches!(
            store.create_host_project_lead_work(&wrong_project),
            Err(StoreError::InvalidWorkExecutionInput)
        ));

        let mut altered_source = input.clone();
        altered_source.source_user_text.push_str(" (updated)");
        assert!(matches!(
            store.create_host_project_lead_work(&altered_source),
            Err(StoreError::CommandPayloadConflict)
        ));

        let mut wrong_lead = input.clone();
        wrong_lead.work.owner = SeatId::new();
        assert!(matches!(
            store.create_host_project_lead_work(&wrong_lead),
            Err(StoreError::ProjectLeadUnavailable)
        ));
        assert!(
            store
                .host_project_lead_work_receipt(&input)
                .unwrap()
                .is_none()
        );
        assert_eq!(store.pending_wakes(project).unwrap().len(), 0);

        let receipt = store.create_host_project_lead_work(&input).unwrap();
        assert_eq!(receipt.task, Some(task));
        assert_eq!(receipt.queue_item, Some(first_obligation));
        assert_eq!(
            store.create_host_project_lead_work(&input).unwrap(),
            receipt
        );
        assert_eq!(store.pending_wakes(project).unwrap()[0].target, lead);
        let events = store
            .events_after(project, hull_core::EventCursor::ZERO, 32)
            .unwrap();
        let work_events: Vec<_> = events
            .events
            .iter()
            .filter(|event| event.correlation == command_id)
            .collect();
        assert_eq!(work_events.len(), 4);
        assert!(
            work_events
                .iter()
                .all(|event| event.actor == hull_core::Actor::User)
        );

        let overlapping_project = ProjectId::new();
        store
            .create_project(CommandId::new(), overlapping_project, "Atlas")
            .unwrap();
        let ambiguous_command = CommandId::new();
        store
            .begin_host_conversation_turn(ambiguous_command, source_text)
            .unwrap();
        let mut ambiguous_input = input.clone();
        ambiguous_input.work.command_id = ambiguous_command;
        ambiguous_input.work.task = TaskId::new();
        ambiguous_input.work.first_obligation = hull_core::QueueItemId::new();
        ambiguous_input.execution_input.path = ProjectRelativePath::new(format!(
            "{project}/work-execution-inputs/{}/ambiguous.json",
            ambiguous_input.work.task
        ))
        .unwrap();
        ambiguous_input.execution_input.content_hash = ContentHash::sha256(b"ambiguous input");
        ambiguous_input.wake = hull_core::WakeId::new();
        assert!(matches!(
            store.create_host_project_lead_work(&ambiguous_input),
            Err(StoreError::InvalidWorkExecutionInput)
        ));
        assert_eq!(store.pending_wakes(project).unwrap().len(), 1);

        store
            .complete_host_conversation_turn(command_id, "Recorded for Atlas Project.")
            .unwrap();
        assert_eq!(
            store.create_host_project_lead_work(&input).unwrap(),
            receipt
        );
        assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
    }

    fn start_lead_run(
        store: &Store,
        project: ProjectId,
        lead: SeatId,
        task: TaskId,
    ) -> (RunId, OwnerFence) {
        let fence = store
            .acquire_owner(
                project,
                lead,
                "lead-delegation-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .unwrap()
            .fence;
        let run = RunId::new();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("lead-task.md").unwrap(),
            ContentHash::sha256(b"lead task"),
        );
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision],
                ),
            )
            .unwrap();
        (run, fence)
    }
}
