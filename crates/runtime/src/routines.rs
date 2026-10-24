use crate::{Runtime, RuntimeError, WorkExecutionInputV1};
use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, Message, MessageId, NextDue, Occurrence,
    OccurrenceDisposition, OccurrenceId, OccurrenceKey, OccurrenceResolution, OccurrenceTiming,
    ProjectId, ProjectRelativePath, QueueItemId, Role, RoutineDefinition, RoutineId,
    RoutineRevision, SourceRevision, TaskId, Timestamp, WakeId,
};
use hull_store::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, CommitReceipt,
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RoutineListItem, RoutineListPage,
    RoutineSchedulerPage, RunRoutineNowInput, RunRoutineNowOutcome, SetRoutinePausedInput,
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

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
        let resolution = crate::routine_scheduler::resolve_nominal(&expected_due.nominal);
        if !crate::routine_scheduler::is_due(&expected_due.nominal, &resolution, now) {
            return Ok(None);
        }
        let following_due = crate::routine_scheduler::following_due(&definition, &resolution, now);
        let command_id = hull_core::CommandId::new();
        let (disposition, task, obligation, wake) = match &resolution {
            OccurrenceResolution::Resolved { .. } => (
                OccurrenceDisposition::Pending,
                Some(TaskId::new()),
                Some(QueueItemId::new()),
                Some(WakeId::new()),
            ),
            OccurrenceResolution::SkippedGap { .. } => (
                OccurrenceDisposition::Skipped {
                    reason: hull_core::SkipReason::DstGap,
                },
                None,
                None,
                None,
            ),
            OccurrenceResolution::Error { .. } => return Ok(None),
        };
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::Scheduled(expected_due.nominal.clone()),
            routine,
            routine_revision: definition.revision,
            timing: OccurrenceTiming::Scheduled { resolution },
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
        let input = AdmitScheduledOccurrenceInput {
            command_id,
            routine,
            expected_revision: definition.revision,
            expected_due,
            following_due,
            scheduled_at: now,
            occurrence,
        };
        Ok(Some(input))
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
        if let Some(replayed) = self
            .store_call({
                let input = input.clone();
                move |store| store.scheduled_occurrence_replay(&input)
            })
            .await?
        {
            return Ok(replayed);
        }
        let item = self
            .store_call({
                let routine = input.routine;
                move |store| store.routine(project, routine)
            })
            .await?
            .ok_or(RuntimeError::Store(hull_store::StoreError::RoutineNotFound))?;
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
        self.store_call(move |store| store.admit_scheduled_occurrence(input))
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
        let _operation = self.begin_public_operation()?;
        if instruction.trim().is_empty() {
            return Err(RuntimeError::InvalidWorkExecutionInput);
        }
        let messages = vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: instruction }],
        )];
        let root = self.inner.artifact_root.clone();
        self.blocking_call(move || write_routine_input(&root, project, messages))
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
                .store_call(move |store| store.run_routine_now(input))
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
            .store_call(move |store| store.run_routine_now(input))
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

fn write_routine_input(
    artifact_root: &Path,
    project: ProjectId,
    messages: Vec<Message>,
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

    let mut artifact_id = None;
    for _ in 0..4 {
        let candidate_id = RoutineId::new().to_string();
        let path = routine_dir.join(format!("{candidate_id}.json"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if file
                    .write_all(&bytes)
                    .and_then(|()| file.sync_all())
                    .is_err()
                {
                    let _ = fs::remove_file(&path);
                    return Err(RuntimeError::ArtifactWrite);
                }
                artifact_id = Some(candidate_id);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(RuntimeError::ArtifactWrite),
        }
    }
    let artifact_id = artifact_id.ok_or(RuntimeError::ArtifactWrite)?;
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
