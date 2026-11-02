use crate::{Runtime, RuntimeError, WorkExecutionInputV1};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, NextDue, NominalRange,
    NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition, OccurrenceId, OccurrenceKey,
    OccurrenceResolution, OccurrenceTiming, OwnerFence, ProjectId, ProjectRelativePath,
    QueueItemId, Role, RoutineDefinition, RoutineId, RoutineRevision, RunId, SkipReason,
    SourceRevision, TaskId, Timestamp, WakeId,
};
use hull_store::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, CommitReceipt,
    CreateRoutineInput, DeleteOwnRoutineInput, DeleteRoutineInput, EditRoutineInput,
    RoutineListItem, RoutineListPage, RoutineSchedulerPage, RunRoutineNowInput,
    RunRoutineNowOutcome, ScheduledOccurrenceHistory, SetRoutinePausedInput,
};
use std::{
    fs,
    future::Future,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_SCHEDULED_CATCH_UP_KEYS: usize = 128;

struct DueNominal {
    due: NextDue,
    resolution: OccurrenceResolution,
    paused: bool,
}

fn due_is_paused(definition: &RoutineDefinition, resolution: &OccurrenceResolution) -> bool {
    let OccurrenceResolution::Resolved { scheduled_for, .. } = resolution else {
        return false;
    };
    definition.paused_ranges.iter().any(|range| {
        *scheduled_for >= range.paused_at
            && range
                .resumed_at
                .is_none_or(|resumed_at| *scheduled_for < resumed_at)
    })
}

fn append_catch_up_history(
    missed: &[DueNominal],
    anchor: OccurrenceId,
    cutoff: Option<Timestamp>,
    now: Timestamp,
    history: &mut Vec<ScheduledOccurrenceHistory>,
) {
    let mut coalesced = Vec::<&DueNominal>::new();
    let flush = |group: &mut Vec<&DueNominal>, history: &mut Vec<ScheduledOccurrenceHistory>| {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            return;
        };
        let key = first.due.nominal.clone();
        let occurrence = scheduled_history_occurrence(
            first,
            now,
            OccurrenceDisposition::Coalesced {
                into: anchor,
                covered: NominalRange {
                    first: key.clone(),
                    last: last.due.nominal.clone(),
                },
                count: u64::try_from(group.len()).unwrap_or(u64::MAX),
            },
        );
        history.push(ScheduledOccurrenceHistory {
            command_id: hull_core::CommandId::new(),
            occurrence,
        });
        group.clear();
    };

    for item in missed {
        match (&item.resolution, item.paused) {
            (OccurrenceResolution::Resolved { scheduled_for, .. }, false)
                if cutoff.is_none_or(|cutoff| *scheduled_for >= cutoff) =>
            {
                coalesced.push(item);
            }
            (resolution, paused) => {
                flush(&mut coalesced, history);
                let reason = if paused {
                    SkipReason::RoutinePaused
                } else if matches!(resolution, OccurrenceResolution::SkippedGap { .. }) {
                    SkipReason::DstGap
                } else {
                    SkipReason::SupersededByCatchUp
                };
                history.push(ScheduledOccurrenceHistory {
                    command_id: hull_core::CommandId::new(),
                    occurrence: scheduled_history_occurrence(
                        item,
                        now,
                        OccurrenceDisposition::Skipped { reason },
                    ),
                });
            }
        }
    }
    flush(&mut coalesced, history);
}

fn scheduled_history_occurrence(
    item: &DueNominal,
    now: Timestamp,
    disposition: OccurrenceDisposition,
) -> Occurrence {
    Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::Scheduled(item.due.nominal.clone()),
        routine: match &item.due.nominal {
            NominalScheduledOccurrenceKey::OneOff { routine, .. }
            | NominalScheduledOccurrenceKey::Recurring { routine, .. } => *routine,
        },
        routine_revision: match &item.due.nominal {
            NominalScheduledOccurrenceKey::OneOff { revision, .. }
            | NominalScheduledOccurrenceKey::Recurring { revision, .. } => *revision,
        },
        timing: OccurrenceTiming::Scheduled {
            resolution: item.resolution.clone(),
        },
        disposition,
        task: None,
        obligation: None,
        wake: None,
        run: None,
        created_at: now,
        delivered_at: None,
        started_at: None,
        finished_at: None,
        result: None,
    }
}

fn collect_due_nominals(
    definition: &RoutineDefinition,
    first_due: NextDue,
    now: Timestamp,
) -> (Vec<DueNominal>, bool) {
    let mut due = first_due;
    let mut missed = Vec::new();
    for _ in 0..=MAX_SCHEDULED_CATCH_UP_KEYS {
        let resolution = crate::routine_scheduler::resolve_nominal(&due.nominal);
        if !crate::routine_scheduler::is_due(&due.nominal, &resolution, now) {
            return (missed, false);
        }
        let paused = due_is_paused(definition, &resolution);
        let item = DueNominal {
            due: due.clone(),
            resolution: resolution.clone(),
            paused,
        };
        missed.push(item);
        let Some(following) =
            crate::routine_scheduler::following_due(definition, &due.nominal, &resolution)
        else {
            return (missed, false);
        };
        if missed.len() > MAX_SCHEDULED_CATCH_UP_KEYS {
            let following_resolution =
                crate::routine_scheduler::resolve_nominal(&following.nominal);
            return (
                missed,
                crate::routine_scheduler::is_due(&following.nominal, &following_resolution, now),
            );
        }
        due = following;
    }
    (missed, false)
}

fn prepare_scheduled_input(
    definition: &RoutineDefinition,
    routine: RoutineId,
    expected_due: NextDue,
    now: Timestamp,
) -> Option<AdmitScheduledOccurrenceInput> {
    let (missed, has_more_due) = collect_due_nominals(definition, expected_due.clone(), now);
    let last_index = missed.len().checked_sub(1)?;
    let cutoff = now
        .as_utc()
        .checked_sub_signed(chrono::Duration::hours(24))
        .map(Timestamp::from_utc);
    let eligible_anchor = missed.iter().rposition(|item| {
        !item.paused
            && matches!(item.resolution, OccurrenceResolution::Resolved { scheduled_for, .. }
                if cutoff.is_none_or(|cutoff| scheduled_for >= cutoff))
    });
    let anchor_index = if has_more_due {
        last_index
    } else {
        eligible_anchor.unwrap_or(last_index)
    };
    let anchor = &missed[anchor_index];
    let command_id = hull_core::CommandId::new();
    let occurrence_id = OccurrenceId::new();
    let mut history = Vec::new();
    append_catch_up_history(
        &missed[..anchor_index],
        occurrence_id,
        cutoff,
        now,
        &mut history,
    );

    let is_candidate = !has_more_due && eligible_anchor == Some(anchor_index);
    let disposition = if is_candidate {
        OccurrenceDisposition::Pending
    } else {
        let reason = if anchor.paused {
            SkipReason::RoutinePaused
        } else if matches!(anchor.resolution, OccurrenceResolution::SkippedGap { .. }) {
            SkipReason::DstGap
        } else {
            SkipReason::SupersededByCatchUp
        };
        OccurrenceDisposition::Skipped { reason }
    };
    let (task, obligation, wake) = if is_candidate {
        (
            Some(TaskId::new()),
            Some(QueueItemId::new()),
            Some(WakeId::new()),
        )
    } else {
        (None, None, None)
    };
    let occurrence = Occurrence {
        id: occurrence_id,
        key: OccurrenceKey::Scheduled(anchor.due.nominal.clone()),
        routine,
        routine_revision: definition.revision,
        timing: OccurrenceTiming::Scheduled {
            resolution: anchor.resolution.clone(),
        },
        disposition,
        task,
        obligation,
        wake,
        run: None,
        created_at: now,
        delivered_at: None,
        started_at: None,
        finished_at: None,
        result: None,
    };
    let following_due = crate::routine_scheduler::following_due(
        definition,
        &anchor.due.nominal,
        &anchor.resolution,
    );

    Some(AdmitScheduledOccurrenceInput {
        command_id,
        routine,
        expected_revision: definition.revision,
        expected_due,
        following_due,
        scheduled_at: now,
        occurrence,
        history,
    })
}

/// Immutable artifact pins created from a user-authored routine instruction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthoredRoutineInput {
    pub payload: ArtifactRef,
    pub source_revision: SourceRevision,
}

/// A stored next-run projection. Runtime does not calculate recurrence here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RoutineNextRunPreview {
    /// No routine with this ID exists in the requested project.
    Missing,
    /// The routine is paused or has been deleted.
    Disabled,
    /// No current-revision next-run projection is available.
    Unavailable,
    /// A due value persisted with the current routine ID and revision.
    Stored {
        routine: RoutineId,
        revision: RoutineRevision,
        due: NextDue,
    },
}

impl Runtime {
    async fn with_routine_admission<T, F>(
        &self,
        project: ProjectId,
        action: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(
                &hull_store::Store,
                &hull_store::ProjectOperationRef,
            ) -> Result<T, hull_store::StoreError>
            + Send
            + 'static,
    {
        self.reconcile_project_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;
        // Callers hold a RuntimeOperationGuard from their public entry point, before this closure
        // can acquire its Store permit. Keeping registration there avoids a shutdown race without
        // starting a nested admission after shutdown has begun.
        self.store_call(move |store| {
            let permit = store.begin_project_operation(project)?;
            let result = action(&store, &permit.as_ref());
            permit.complete_without_generation(&store)?;
            result
        })
        .await
    }

    /// Reads one bounded, immutable-ID page for the scheduler.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down, the project is missing, or the page is invalid.
    pub async fn scheduler_routines(
        &self,
        project: ProjectId,
        after: Option<RoutineId>,
        limit: usize,
    ) -> Result<RoutineSchedulerPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.scheduler_routines(project, after, limit))
            .await
    }

    /// Freezes one due routine occurrence candidate for exact retry.
    ///
    /// The returned input owns its command, occurrence, task, obligation, and wake identifiers.
    /// Keep and resubmit this exact value after an ambiguous admission result. Missing, disabled,
    /// or not-yet-due routines return `None` without side effects.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or the routine read fails.
    pub async fn prepare_scheduled_occurrence(
        &self,
        project: ProjectId,
        routine: RoutineId,
        now: Timestamp,
    ) -> Result<Option<AdmitScheduledOccurrenceInput>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let Some(item) = self
            .store_call(move |store| store.routine(project, routine))
            .await?
        else {
            return Ok(None);
        };
        if item.deleted_at.is_some() || !item.definition.enabled {
            return Ok(None);
        }
        let definition = item.definition;
        let Some(expected_due) = definition.next_due.clone() else {
            return Ok(None);
        };
        Ok(prepare_scheduled_input(
            &definition,
            routine,
            expected_due,
            now,
        ))
    }

    /// Atomically admits a frozen occurrence after replay lookup and payload verification.
    ///
    /// # Errors
    /// Returns an error when Runtime is stopping, a pinned input is unavailable, the revision or
    /// due compare-and-swap is stale, or Store rejects any linked write.
    pub async fn admit_scheduled_occurrence(
        &self,
        project: ProjectId,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<AdmitScheduledOccurrenceOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let (routine_project, item) = self
            .store_call({
                let routine = input.routine;
                move |store| store.routine_with_project(routine)
            })
            .await?
            .ok_or(RuntimeError::Store(hull_store::StoreError::RoutineNotFound))?;
        if routine_project != project {
            return Err(RuntimeError::Store(
                hull_store::StoreError::InvalidOperationPermit,
            ));
        }
        if let Some(replayed) = self
            .store_call({
                let input = input.clone();
                move |store| store.scheduled_occurrence_replay(&input)
            })
            .await?
        {
            return Ok(replayed);
        }
        if item.definition.revision == input.expected_revision
            && matches!(input.occurrence.disposition, OccurrenceDisposition::Pending)
        {
            self.verify_routine_payload(
                project,
                item.definition.work.payload,
                item.definition.work.source_revision,
            )
            .await?;
        }
        self.with_routine_admission(project, move |store, operation| {
            store.admit_scheduled_occurrence(input, operation)
        })
        .await
    }

    /// Creates and admits one due occurrence using the normal pinned-input and wake path.
    ///
    /// Callers that need to retry an ambiguous result should use
    /// [`Self::prepare_scheduled_occurrence`] and [`Self::admit_scheduled_occurrence`] to retain
    /// the exact immutable candidate.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down, authored pins are unavailable, or Store
    /// rejects the revision-pinned admission.
    pub async fn fire_routine_if_due(
        &self,
        project: ProjectId,
        routine: RoutineId,
        now: Timestamp,
    ) -> Result<Option<AdmitScheduledOccurrenceOutcome>, RuntimeError> {
        let Some(input) = self
            .prepare_scheduled_occurrence(project, routine, now)
            .await?
        else {
            return Ok(None);
        };
        self.admit_scheduled_occurrence(project, input)
            .await
            .map(Some)
    }

    /// Writes a versioned, immutable execution-input artifact for an authored routine instruction.
    ///
    /// The artifact and source revision deliberately point at the same authored bytes. This keeps
    /// the executable input and its source pin inseparable until a richer source editor exists.
    ///
    /// # Errors
    /// Returns an error for blank or oversized input, an unavailable Runtime, or an unsafe or
    /// unwritable artifact directory.
    pub async fn author_routine_input(
        &self,
        project: ProjectId,
        instruction: String,
    ) -> Result<AuthoredRoutineInput, RuntimeError> {
        self.author_routine_input_with_message_id(project, instruction, MessageId::new())
            .await
    }

    pub(crate) async fn author_routine_input_for_tool(
        &self,
        project: ProjectId,
        instruction: String,
        message_id: MessageId,
    ) -> Result<AuthoredRoutineInput, RuntimeError> {
        self.author_routine_input_with_message_id(project, instruction, message_id)
            .await
    }

    async fn author_routine_input_with_message_id(
        &self,
        project: ProjectId,
        instruction: String,
        message_id: MessageId,
    ) -> Result<AuthoredRoutineInput, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if instruction.trim().is_empty() {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let artifact_id = RoutineId::from_uuid(message_id.as_uuid()).to_string();
        let messages = vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text { text: instruction }],
        )];
        let root = self.inner.artifact_root.clone();
        self.blocking_call(move || write_routine_input(&root, project, messages, &artifact_id))
            .await
    }

    /// Persists a validated routine after confirming its immutable work payload is present and pinned.
    ///
    /// # Errors
    /// Returns an error when the payload is outside the project's artifact namespace, its file
    /// cannot be read or hash-verified, Runtime is shutting down, or Store rejects the command.
    pub async fn create_routine(
        &self,
        mut input: CreateRoutineInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        self.verify_routine_payload(
            input.definition.scope.project(),
            input.definition.work.payload.clone(),
            input.definition.work.source_revision.clone(),
        )
        .await?;
        let receipt = self
            .store_call(move |store| store.create_routine(input))
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(receipt)
    }

    pub(crate) async fn create_routine_for_lead(
        &self,
        mut input: CreateRoutineInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        self.verify_routine_payload(
            input.definition.scope.project(),
            input.definition.work.payload.clone(),
            input.definition.work.source_revision.clone(),
        )
        .await?;
        let receipt = self
            .store_call(move |store| store.create_routine_for_lead(input, run, fence))
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(receipt)
    }

    pub(crate) async fn create_routine_for_seat(
        &self,
        mut input: CreateRoutineInput,
        run: RunId,
        fence: OwnerFence,
        cancellation: &CancellationToken,
    ) -> Result<Option<CommitReceipt>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        let receipt = verify_then_submit_if_not_cancelled(
            cancellation,
            self.verify_routine_payload(
                input.definition.scope.project(),
                input.definition.work.payload.clone(),
                input.definition.work.source_revision.clone(),
            ),
            || self.store_call(move |store| store.create_routine_for_seat(input, run, fence)),
        )
        .await?;
        let Some(receipt) = receipt else {
            return Ok(None);
        };
        self.inner.routine_scheduler_changed.notify_one();
        Ok(Some(receipt))
    }

    /// Persists a new immutable routine revision after validating its pinned work payload.
    ///
    /// # Errors
    /// Returns an error when the payload is outside the project's artifact namespace, its file
    /// cannot be read or hash-verified, Runtime is shutting down, or Store rejects the revision.
    pub async fn edit_routine(
        &self,
        mut input: EditRoutineInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        self.verify_routine_payload(
            input.definition.scope.project(),
            input.definition.work.payload.clone(),
            input.definition.work.source_revision.clone(),
        )
        .await?;
        let receipt = self
            .store_call(move |store| store.edit_routine(input))
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(receipt)
    }

    /// Pauses or resumes a routine using its current definition revision.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the revision transition.
    pub async fn set_routine_paused(
        &self,
        input: SetRoutinePausedInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let receipt = self
            .store_call(move |store| store.set_routine_paused(input))
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(receipt)
    }

    /// Soft-deletes a routine using its current definition revision.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the revision transition.
    pub async fn delete_routine(
        &self,
        input: DeleteRoutineInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let receipt = self
            .store_call(move |store| store.delete_routine(input))
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(receipt)
    }

    /// Soft-deletes a routine after Store atomically confirms it is targeted to this seat.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the ownership or revision.
    pub(crate) async fn delete_own_routine(
        &self,
        input: DeleteOwnRoutineInput,
    ) -> Result<CommitReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let receipt = self
            .store_call(move |store| store.delete_own_routine(input))
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(receipt)
    }

    /// Reads one project-scoped routine, including its soft-delete marker.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or the Store read fails.
    pub async fn routine(
        &self,
        project: ProjectId,
        routine: RoutineId,
    ) -> Result<Option<RoutineListItem>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.routine(project, routine))
            .await
    }

    /// Reads one bounded page of routines in stable project-local order.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down, the project is missing, or bounds are invalid.
    pub async fn list_routines(
        &self,
        project: ProjectId,
        offset: usize,
        limit: usize,
    ) -> Result<RoutineListPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.list_routines(project, offset, limit))
            .await
    }

    /// Reads the current revision's persisted next-run projection without local schedule arithmetic.
    ///
    /// A due value is returned only when its embedded routine and revision match the confirmed
    /// definition. Missing or stale projections remain unavailable rather than being recalculated.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or the Store read fails.
    pub async fn preview_routine_next(
        &self,
        project: ProjectId,
        routine: RoutineId,
    ) -> Result<RoutineNextRunPreview, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let item = self
            .store_call(move |store| store.routine(project, routine))
            .await?;
        Ok(preview_item(item))
    }

    /// Creates the task, pending obligation, pinned input, wake, and occurrence atomically.
    ///
    /// Runtime verifies the routine's authored payload before entering the Store transaction. The
    /// Store still performs revision CAS and command replay checks inside that transaction.
    ///
    /// # Errors
    /// Returns an error when the routine is missing, the payload file is absent or has changed,
    /// Runtime is shutting down, or Store rejects the command.
    pub async fn run_routine_now(
        &self,
        input: RunRoutineNowInput,
    ) -> Result<RunRoutineNowOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let replay_input = input.clone();
        if let Some(outcome) = self
            .store_call(move |store| store.routine_run_now_replay(&replay_input))
            .await?
        {
            return Ok(outcome);
        }
        let (project, item) = self
            .store_call({
                let routine = input.routine;
                move |store| store.routine_with_project(routine)
            })
            .await?
            .ok_or(RuntimeError::Store(hull_store::StoreError::RoutineNotFound))?;
        if item.definition.revision != input.expected_revision || item.deleted_at.is_some() {
            let outcome = self
                .with_routine_admission(project, move |store, operation| {
                    store.run_routine_now(input, operation)
                })
                .await?;
            self.inner.routine_scheduler_changed.notify_one();
            return Ok(outcome);
        }
        self.verify_routine_payload(
            project,
            item.definition.work.payload,
            item.definition.work.source_revision,
        )
        .await?;
        let outcome = self
            .with_routine_admission(project, move |store, operation| {
                store.run_routine_now(input, operation)
            })
            .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(outcome)
    }

    async fn verify_routine_payload(
        &self,
        project: ProjectId,
        payload: hull_core::ArtifactRef,
        source_revision: SourceRevision,
    ) -> Result<(), RuntimeError> {
        let project_namespace = project.to_string();
        let belongs_to_project = |path: &ProjectRelativePath| {
            path.as_str()
                .split_once('/')
                .is_some_and(|(namespace, _)| namespace == project_namespace)
        };
        if !belongs_to_project(&payload.path) || !belongs_to_project(&source_revision.path) {
            return Err(RuntimeError::ArtifactWrite);
        }
        let source = hull_core::ArtifactRef {
            path: source_revision.path,
            content_hash: source_revision.content_hash,
            media_type: None,
        };
        let root: PathBuf = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            crate::workflows::verify_artifact_file(&root, &payload)?;
            crate::workflows::verify_artifact_file(&root, &source)
        })
        .await
    }
}

async fn verify_then_submit_if_not_cancelled<T, V, S, Fut>(
    cancellation: &CancellationToken,
    verification: V,
    submit: S,
) -> Result<Option<T>, RuntimeError>
where
    V: Future<Output = Result<(), RuntimeError>>,
    S: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, RuntimeError>>,
{
    verification.await?;
    if cancellation.is_cancelled() {
        return Ok(None);
    }
    submit().await.map(Some)
}

fn write_routine_input(
    artifact_root: &Path,
    project: ProjectId,
    messages: Vec<Message>,
    artifact_id: &str,
) -> Result<AuthoredRoutineInput, RuntimeError> {
    let input = WorkExecutionInputV1 {
        version: 1,
        messages,
    };
    let bytes = serde_json::to_vec(&input).map_err(|_| RuntimeError::InvalidWorkExecutionInput)?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(RuntimeError::InvalidWorkExecutionInput);
    }

    fs::create_dir_all(artifact_root).map_err(|_| RuntimeError::ArtifactWrite)?;
    let root = fs::canonicalize(artifact_root).map_err(|_| RuntimeError::ArtifactWrite)?;
    let project_dir = root.join(project.to_string());
    fs::create_dir_all(&project_dir).map_err(|_| RuntimeError::ArtifactWrite)?;
    if fs::symlink_metadata(&project_dir)
        .map_err(|_| RuntimeError::ArtifactWrite)?
        .file_type()
        .is_symlink()
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    let project_dir = fs::canonicalize(project_dir).map_err(|_| RuntimeError::ArtifactWrite)?;
    if !project_dir.starts_with(&root) {
        return Err(RuntimeError::ArtifactWrite);
    }

    let routine_dir = project_dir.join("routines");
    fs::create_dir_all(&routine_dir).map_err(|_| RuntimeError::ArtifactWrite)?;
    if fs::symlink_metadata(&routine_dir)
        .map_err(|_| RuntimeError::ArtifactWrite)?
        .file_type()
        .is_symlink()
    {
        return Err(RuntimeError::ArtifactWrite);
    }
    let routine_dir = fs::canonicalize(routine_dir).map_err(|_| RuntimeError::ArtifactWrite)?;
    if !routine_dir.starts_with(&root) {
        return Err(RuntimeError::ArtifactWrite);
    }

    let path = routine_dir.join(format!("{artifact_id}.json"));
    publish_routine_input(&routine_dir, &path, &bytes, |temporary, bytes| {
        temporary.write_all(bytes)
    })?;
    let relative = ProjectRelativePath::new(format!("{project}/routines/{artifact_id}.json"))
        .map_err(|_| RuntimeError::ArtifactWrite)?;
    let content_hash = ContentHash::sha256(&bytes);
    let payload = ArtifactRef {
        path: relative.clone(),
        content_hash: content_hash.clone(),
        media_type: Some("application/json".to_owned()),
    };
    let source_revision = SourceRevision::new(relative, content_hash);
    Ok(AuthoredRoutineInput {
        payload,
        source_revision,
    })
}

fn publish_routine_input(
    directory: &Path,
    destination: &Path,
    bytes: &[u8],
    write_content: impl FnOnce(&mut tempfile::NamedTempFile, &[u8]) -> io::Result<()>,
) -> Result<(), RuntimeError> {
    let mut temporary =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| RuntimeError::ArtifactWrite)?;
    write_content(&mut temporary, bytes).map_err(|_| RuntimeError::ArtifactWrite)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| RuntimeError::ArtifactWrite)?;

    match temporary.persist_noclobber(destination) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata =
                fs::symlink_metadata(destination).map_err(|_| RuntimeError::ArtifactWrite)?;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || fs::read(destination).map_err(|_| RuntimeError::ArtifactWrite)? != bytes
            {
                return Err(RuntimeError::ArtifactWrite);
            }
            Ok(())
        }
        Err(_) => Err(RuntimeError::ArtifactWrite),
    }
}

fn preview_projection(definition: RoutineDefinition) -> RoutineNextRunPreview {
    let Some(due) = definition.next_due else {
        return RoutineNextRunPreview::Unavailable;
    };
    let due_identity = match &due.nominal {
        hull_core::NominalScheduledOccurrenceKey::OneOff {
            routine, revision, ..
        }
        | hull_core::NominalScheduledOccurrenceKey::Recurring {
            routine, revision, ..
        } => (*routine, *revision),
    };
    if due_identity != (definition.id, definition.revision) {
        return RoutineNextRunPreview::Unavailable;
    }
    RoutineNextRunPreview::Stored {
        routine: definition.id,
        revision: definition.revision,
        due,
    }
}

fn preview_item(item: Option<RoutineListItem>) -> RoutineNextRunPreview {
    match item {
        None => RoutineNextRunPreview::Missing,
        Some(item) if item.deleted_at.is_some() || !item.definition.enabled => {
            RoutineNextRunPreview::Disabled
        }
        Some(item) => preview_projection(item.definition),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{NominalScheduledOccurrenceKey, RoutineRevision, Timestamp};

    #[tokio::test]
    async fn stop_during_routine_payload_verification_prevents_store_submission() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::sync::oneshot;

        let cancellation = CancellationToken::new();
        let (verification_started_tx, verification_started_rx) = oneshot::channel();
        let (resume_verification_tx, resume_verification_rx) = oneshot::channel();
        let verification = async move {
            let _ = verification_started_tx.send(());
            resume_verification_rx.await.unwrap();
            Ok(())
        };
        let submissions = Arc::new(AtomicUsize::new(0));
        let submit_count = Arc::clone(&submissions);
        let mut operation = Box::pin(verify_then_submit_if_not_cancelled(
            &cancellation,
            verification,
            move || async move {
                submit_count.fetch_add(1, Ordering::SeqCst);
                Ok::<_, RuntimeError>(())
            },
        ));

        tokio::select! {
            started = verification_started_rx => assert!(started.is_ok()),
            result = &mut operation => panic!("Store submission must remain behind payload verification: {result:?}"),
        }
        cancellation.cancel();
        resume_verification_tx.send(()).unwrap();

        assert_eq!(operation.await.unwrap(), None);
        assert_eq!(submissions.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missed_ticks_coalesce_exact_ranges_and_keep_paused_ticks_explicit() {
        let routine = RoutineId::new();
        let revision = RoutineRevision::FIRST;
        let now = Timestamp::now();
        let due = |hours_ago| {
            let at = Timestamp::from_utc(now.as_utc() - chrono::Duration::hours(hours_ago));
            DueNominal {
                due: NextDue {
                    nominal: NominalScheduledOccurrenceKey::OneOff {
                        routine,
                        revision,
                        at,
                    },
                    resolved_at: Some(at),
                },
                resolution: OccurrenceResolution::Resolved {
                    scheduled_for: at,
                    offset_seconds: 0,
                },
                paused: hours_ago == 2,
            }
        };
        let missed = vec![due(4), due(3), due(2), due(1)];
        let anchor = OccurrenceId::new();
        let mut history = Vec::new();

        append_catch_up_history(
            &missed,
            anchor,
            Some(Timestamp::from_utc(
                now.as_utc() - chrono::Duration::hours(24),
            )),
            now,
            &mut history,
        );

        assert_eq!(history.len(), 3);
        assert!(matches!(
            &history[0].occurrence.disposition,
            OccurrenceDisposition::Coalesced { into, count: 2, .. } if *into == anchor
        ));
        assert!(matches!(
            &history[1].occurrence.disposition,
            OccurrenceDisposition::Skipped {
                reason: SkipReason::RoutinePaused
            }
        ));
        assert!(matches!(
            &history[2].occurrence.disposition,
            OccurrenceDisposition::Coalesced { into, count: 1, .. } if *into == anchor
        ));
        let OccurrenceDisposition::Coalesced { covered, .. } = &history[0].occurrence.disposition
        else {
            unreachable!("the first resolved range is coalesced");
        };
        assert_eq!(covered.first, missed[0].due.nominal);
        assert_eq!(covered.last, missed[1].due.nominal);
    }

    #[test]
    fn authored_instruction_is_readable_from_its_project_scoped_hash_pin() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let instruction = "Review the latest release notes and report risks.";
        let authored = write_routine_input(
            root.path(),
            project,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: instruction.to_owned(),
                }],
            )],
            &RoutineId::new().to_string(),
        )
        .unwrap();

        assert!(
            authored
                .payload
                .path
                .as_str()
                .starts_with(&format!("{project}/routines/"))
        );
        assert_eq!(
            authored.payload.content_hash,
            authored.source_revision.content_hash
        );
        assert_eq!(authored.payload.path, authored.source_revision.path);
        let loaded =
            crate::workflows::read_work_execution_input(root.path(), project, &authored.payload)
                .unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(
            loaded.messages[0].content(),
            &[ContentBlock::Text {
                text: instruction.to_owned(),
            }]
        );
    }

    #[test]
    fn interrupted_routine_payload_write_never_publishes_partial_final_artifact() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("routine.json");
        let complete = br#"{"version":1,"messages":[]}"#;

        let interrupted =
            publish_routine_input(root.path(), &destination, complete, |temporary, bytes| {
                temporary.write_all(&bytes[..8])?;
                Err(std::io::Error::other("simulated interrupted write"))
            });
        assert!(interrupted.is_err());
        assert!(!destination.exists());

        publish_routine_input(root.path(), &destination, complete, |temporary, bytes| {
            temporary.write_all(bytes)
        })
        .unwrap();
        assert_eq!(fs::read(destination).unwrap(), complete);
    }

    #[test]
    fn stored_preview_is_revision_pinned_and_preserves_unresolved_time() {
        let mut definition = fixture_definition();
        let due = NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine: definition.id,
                revision: definition.revision,
                at: Timestamp::from_utc(Timestamp::now().as_utc() - chrono::Duration::days(2)),
            },
            resolved_at: None,
        };
        definition.next_due = Some(due.clone());
        assert_eq!(
            preview_projection(definition.clone()),
            RoutineNextRunPreview::Stored {
                routine: definition.id,
                revision: definition.revision,
                due,
            }
        );

        definition.revision = definition.revision.next().unwrap();
        assert_eq!(
            preview_projection(definition),
            RoutineNextRunPreview::Unavailable
        );
    }

    #[test]
    fn missing_projection_is_unavailable_and_disabled_definition_is_not_due() {
        let mut definition = fixture_definition();
        assert_eq!(
            preview_projection(definition.clone()),
            RoutineNextRunPreview::Unavailable
        );
        definition.enabled = false;
        assert_eq!(
            preview_item(Some(RoutineListItem {
                definition,
                deleted_at: None,
                last_run: None,
            })),
            RoutineNextRunPreview::Disabled
        );
        assert_eq!(preview_item(None), RoutineNextRunPreview::Missing);
    }

    fn fixture_definition() -> RoutineDefinition {
        use hull_core::{
            ArtifactRef, ContentHash, MissedRunPolicy, PinnedRoutineWork, ProjectRelativePath,
            Recurrence, Scope, SeatId, SourceRevision,
        };
        let path = ProjectRelativePath::new("project/routine.json").unwrap();
        RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: Scope::new(ProjectId::new(), None, None).unwrap(),
            target: SeatId::new(),
            work: PinnedRoutineWork {
                outcome: "done".into(),
                done_condition: "verified".into(),
                payload: ArtifactRef {
                    path: path.clone(),
                    content_hash: ContentHash::sha256(b"payload"),
                    media_type: Some("application/json".into()),
                },
                source_revision: SourceRevision::new(path, ContentHash::sha256(b"source")),
            },
            recurrence: Recurrence::OneOff {
                at: Timestamp::now(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        }
    }
}
