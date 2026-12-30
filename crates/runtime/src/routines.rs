use crate::{Runtime, RuntimeError};
use hull_core::{
    AdmitScheduledOccurrenceInput, CreateRoutineInput, DeleteOwnRoutineInput, DeleteRoutineInput,
    EditRoutineInput, RoutineListItem, RoutineListPage, SetRoutinePausedInput,
};
use hull_core::{
    NextDue, Occurrence, OccurrenceDisposition, OccurrenceId, OccurrenceKey, OccurrenceResolution,
    OccurrenceTiming, ProjectId, RoutineDefinition, RoutineId, RunId, TaskId, Timestamp,
};

const MAX_SCHEDULED_CATCH_UP_KEYS: usize = 128;

/// Advances past every due time and starts only the latest one that resolved, fell outside a
/// pause and is at most 24 hours old. Times that do not run leave no record. The Store rechecks
/// the definition's revision and due time when it admits the input.
pub(crate) fn prepare_scheduled_input(
    definition: &RoutineDefinition,
    now: Timestamp,
) -> Option<AdmitScheduledOccurrenceInput> {
    let expected_due = definition.next_due.clone()?;
    let cutoff = now
        .as_utc()
        .checked_sub(jiff::SignedDuration::from_hours(24))
        .ok()
        .and_then(Timestamp::from_utc);
    let mut nominal = expected_due.nominal.clone();
    let mut resolution = crate::routine_scheduler::resolve_nominal(&nominal);
    if !crate::routine_scheduler::is_due(&nominal, &resolution, now) {
        return None;
    }
    let mut latest = None;
    let mut following_due;
    let mut visited = 0;
    loop {
        visited += 1;
        if let OccurrenceResolution::Resolved { scheduled_for, .. } = resolution
            && cutoff.is_none_or(|cutoff| scheduled_for >= cutoff)
            && !definition.paused_ranges.iter().any(|range| {
                scheduled_for >= range.paused_at
                    && range
                        .resumed_at
                        .is_none_or(|resumed_at| scheduled_for < resumed_at)
            })
        {
            latest = Some((nominal.clone(), resolution.clone()));
        }
        following_due = crate::routine_scheduler::following_due(definition, &nominal, &resolution);
        let Some(next) = &following_due else {
            break;
        };
        let next_resolution = crate::routine_scheduler::resolve_nominal(&next.nominal);
        if !crate::routine_scheduler::is_due(&next.nominal, &next_resolution, now) {
            break;
        }
        if visited == MAX_SCHEDULED_CATCH_UP_KEYS {
            // ponytail: a long backlog only advances here; the next pass reaches the recent times.
            latest = None;
            break;
        }
        nominal = next.nominal.clone();
        resolution = next_resolution;
    }
    let occurrence = latest.map(|(nominal, resolution)| Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::Scheduled(nominal),
        routine: definition.id,
        routine_revision: definition.revision,
        timing: OccurrenceTiming::Scheduled { resolution },
        disposition: OccurrenceDisposition::Pending,
        task: Some(TaskId::new()),
        run: None,
        created_at: now,
        started_at: None,
        finished_at: None,
        result: None,
    });
    Some(AdmitScheduledOccurrenceInput {
        expected_due,
        following_due,
        occurrence,
    })
}

impl Runtime {
    async fn with_routine_admission<T, F>(
        &self,
        project: ProjectId,
        action: F,
    ) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(&hull_store::Store, ProjectId) -> Result<T, hull_store::StoreError>
            + Send
            + 'static,
    {
        self.store_change(Some(project), None, move |store| action(&store, project))
            .await
    }

    /// Freezes the next schedule advance, and the run it starts if any, for exact retry.
    ///
    /// The returned input owns its occurrence and task identifiers.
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
        Ok(self
            .store_call(move |store| store.routine(project, routine))
            .await?
            .filter(|item| item.deleted_at.is_none() && item.definition.enabled)
            .and_then(|item| prepare_scheduled_input(&item.definition, now)))
    }

    /// Atomically advances the schedule and starts the frozen run, if any. Returns the started run,
    /// or `None` when nothing was due to run or another run of this routine is still active.
    ///
    /// # Errors
    /// Returns an error when Runtime is stopping, the routine is not in the project, the revision
    /// or due compare-and-swap is stale, or Store rejects any linked write.
    pub async fn admit_scheduled_occurrence(
        &self,
        project: ProjectId,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<Option<Occurrence>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.with_routine_admission(project, move |store, project| {
            store.admit_scheduled_occurrence(input, project)
        })
        .await
    }

    /// Moves a recurring routine past its next due time without starting a run. Later times run
    /// as usual. The Store compares `expected_due` with the saved one, so a stale or repeated skip
    /// is a revision conflict and never skips twice.
    ///
    /// # Errors
    /// Returns an error when Runtime is stopping, the routine is missing, not recurring, paused,
    /// or no longer due at `expected_due`, or Store rejects the write.
    pub async fn skip_next_routine_run(
        &self,
        project: ProjectId,
        expected_due: NextDue,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let (routine, _) = expected_due.nominal.routine_revision();
        let definition = self
            .store_call(move |store| store.routine(project, routine))
            .await?
            .filter(|item| item.deleted_at.is_none())
            .ok_or(RuntimeError::from_store(hull_store::StoreError::Routine(
                hull_store::RoutineErrorKind::NotFound,
            )))?
            .definition;
        let resolution = crate::routine_scheduler::resolve_nominal(&expected_due.nominal);
        let following_due = crate::routine_scheduler::following_due(
            &definition,
            &expected_due.nominal,
            &resolution,
        );
        if following_due.is_none()
            && !matches!(
                definition.recurrence,
                hull_core::Recurrence::Interval { .. }
            )
        {
            return Err(RuntimeError::InvalidProjectCommand);
        }
        let input = AdmitScheduledOccurrenceInput {
            expected_due,
            following_due,
            occurrence: None,
        };
        self.with_routine_admission(project, move |store, project| {
            store.admit_scheduled_occurrence(input, project)
        })
        .await
        .map(|_| ())
    }

    /// Persists a validated routine.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the command.
    pub async fn create_routine(&self, mut input: CreateRoutineInput) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        let project = input.definition.scope.project();
        self.store_change(Some(project), None, move |store| {
            store.create_routine(input)
        })
        .await
    }

    /// Runs inside the calling seat's admitted turn, so it does not take public admission again.
    pub(crate) async fn create_routine_for_run_owner(
        &self,
        mut input: CreateRoutineInput,
        run: RunId,
        owner: hull_core::SeatId,
    ) -> Result<RoutineDefinition, RuntimeError> {
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        let project = input.definition.scope.project();
        self.store_change(Some(project), None, move |store| {
            store.create_routine_for_seat(input, run, owner)
        })
        .await
    }

    /// Persists a new immutable routine revision. Tasks it already created keep their own
    /// instruction.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the revision.
    pub async fn edit_routine(&self, mut input: EditRoutineInput) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        input.definition.next_due =
            crate::routine_scheduler::next_due(&input.definition, input.scheduled_at);
        let project = input.definition.scope.project();
        self.store_change(Some(project), None, move |store| store.edit_routine(input))
            .await
    }

    /// Pauses or resumes a routine using its current definition revision.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the revision transition.
    pub async fn set_routine_paused(
        &self,
        input: SetRoutinePausedInput,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(None, None, move |store| store.set_routine_paused(input))
            .await
    }

    /// Soft-deletes a routine using its current definition revision.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store rejects the revision transition.
    pub async fn delete_routine(&self, input: DeleteRoutineInput) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(None, None, move |store| store.delete_routine(input))
            .await
    }

    /// Soft-deletes a routine after Store atomically confirms it is targeted to this seat.
    /// Runs inside the calling seat's admitted turn, so it does not take public admission again.
    ///
    /// # Errors
    /// Returns an error when Store rejects the ownership or revision, or the Store is closed.
    pub(crate) async fn delete_own_routine(
        &self,
        input: DeleteOwnRoutineInput,
    ) -> Result<(), RuntimeError> {
        let project = input.project;
        self.store_change(Some(project), None, move |store| {
            store.delete_own_routine(input)
        })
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
        self.store_call(move |store| store.routine(project, routine))
            .await
    }

    /// Reads up to 25 finished runs for the selected project and routine, newest first.
    ///
    /// # Errors
    /// Returns an error on shutdown or if the records cannot be read.
    pub async fn routine_history(
        &self,
        project: ProjectId,
        routine: RoutineId,
        offset: usize,
    ) -> Result<Vec<hull_core::RoutineLastRun>, RuntimeError> {
        self.store_call(move |store| store.routine_history(project, routine, offset))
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
        self.store_call(move |store| store.list_routines(project, offset, limit))
            .await
    }

    /// Creates the task with its own copy of the instruction, its queued assignment, and the occurrence
    /// atomically. The Store performs revision CAS inside that transaction.
    ///
    /// # Errors
    /// Returns an error when the routine is missing, Runtime is shutting down, or Store rejects
    /// the command.
    pub async fn run_routine_now(
        &self,
        occurrence: Occurrence,
    ) -> Result<Occurrence, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let (project, _) = self
            .store_call({
                let routine = occurrence.routine;
                move |store| store.routine_with_project(routine)
            })
            .await?
            .ok_or(RuntimeError::from_store(hull_store::StoreError::Routine(
                hull_store::RoutineErrorKind::NotFound,
            )))?;
        let outcome = self
            .with_routine_admission(project, move |store, project| {
                store.run_routine_now(occurrence, project)
            })
            .await?;
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests;
