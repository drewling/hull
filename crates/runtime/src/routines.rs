use crate::{Runtime, RuntimeError};
use hull_core::{NextDue, ProjectId, RoutineDefinition, RoutineId, RoutineRevision};
use hull_store::{
    CommitReceipt, CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RoutineListItem,
    RoutineListPage, RunRoutineNowInput, RunRoutineNowOutcome, SetRoutinePausedInput,
};
use std::path::PathBuf;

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
        )
        .await?;
        self.store_call(move |store| store.create_routine(input))
            .await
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
        )
        .await?;
        self.store_call(move |store| store.edit_routine(input))
            .await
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
        self.store_call(move |store| store.set_routine_paused(input))
            .await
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
        self.store_call(move |store| store.delete_routine(input))
            .await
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
            return self
                .store_call(move |store| store.run_routine_now(input))
                .await;
        }
        self.verify_routine_payload(project, item.definition.work.payload)
            .await?;
        self.store_call(move |store| store.run_routine_now(input))
            .await
    }

    async fn verify_routine_payload(
        &self,
        project: ProjectId,
        payload: hull_core::ArtifactRef,
    ) -> Result<(), RuntimeError> {
        if payload
            .path
            .as_str()
            .split_once('/')
            .is_none_or(|(namespace, _)| namespace != project.to_string())
        {
            return Err(RuntimeError::ArtifactWrite);
        }
        let root: PathBuf = self.inner.artifact_root.clone();
        self.blocking_call(move || crate::workflows::verify_artifact_file(&root, &payload))
            .await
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
