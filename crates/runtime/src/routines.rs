use crate::{Runtime, RuntimeError};
use hull_core::{
    AdmitScheduledOccurrenceInput, CreateRoutineInput, DeleteOwnRoutineInput, DeleteRoutineInput,
    EditRoutineInput, RoutineListItem, RoutineListPage, SetRoutinePausedInput,
};
use hull_core::{
    NextDue, NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition, OccurrenceId,
    OccurrenceKey, OccurrenceResolution, OccurrenceTiming, ProjectId, RoutineDefinition, RoutineId,
    RunId, SkipReason, TaskId, Timestamp, WakeId,
};

const MAX_SCHEDULED_CATCH_UP_KEYS: usize = 128;

struct DueNominal {
    due: NextDue,
    resolution: OccurrenceResolution,
    paused: bool,
}

fn append_catch_up_history(
    missed: &[DueNominal],
    cutoff: Option<Timestamp>,
    now: Timestamp,
    history: &mut Vec<Occurrence>,
) {
    for item in missed {
        let reason = if item.paused {
            SkipReason::RoutinePaused
        } else if matches!(item.resolution, OccurrenceResolution::SkippedGap { .. }) {
            SkipReason::DstGap
        } else if matches!(item.resolution, OccurrenceResolution::Error { .. })
            || matches!(item.resolution, OccurrenceResolution::Resolved { scheduled_for, .. }
                if cutoff.is_some_and(|cutoff| scheduled_for < cutoff))
        {
            SkipReason::SupersededByCatchUp
        } else {
            continue;
        };
        history.push(scheduled_history_occurrence(
            item,
            now,
            OccurrenceDisposition::Skipped { reason },
        ));
    }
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
        wake: None,
        run: None,
        created_at: now,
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
        let paused = match &resolution {
            OccurrenceResolution::Resolved { scheduled_for, .. } => {
                definition.paused_ranges.iter().any(|range| {
                    *scheduled_for >= range.paused_at
                        && range
                            .resumed_at
                            .is_none_or(|resumed_at| *scheduled_for < resumed_at)
                })
            }
            _ => false,
        };
        let following =
            crate::routine_scheduler::following_due(definition, &due.nominal, &resolution);
        missed.push(DueNominal {
            due,
            resolution,
            paused,
        });
        let Some(following) = following else {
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
        .checked_sub(jiff::SignedDuration::from_hours(24))
        .ok()
        .and_then(Timestamp::from_utc);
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
    let occurrence_id = OccurrenceId::new();
    let mut history = Vec::new();
    append_catch_up_history(&missed[..anchor_index], cutoff, now, &mut history);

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
    let (task, wake) = if is_candidate {
        (Some(TaskId::new()), Some(WakeId::new()))
    } else {
        (None, None)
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
        wake,
        run: None,
        created_at: now,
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
        expected_due,
        following_due,
        occurrence,
        history,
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

    /// Freezes one due routine occurrence candidate for exact retry.
    ///
    /// The returned input owns its command, occurrence, task, and wake identifiers.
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

    /// Atomically admits a frozen occurrence.
    ///
    /// # Errors
    /// Returns an error when Runtime is stopping, the routine is not in the project, the revision
    /// or due compare-and-swap is stale, or Store rejects any linked write.
    pub async fn admit_scheduled_occurrence(
        &self,
        project: ProjectId,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<Occurrence, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.with_routine_admission(project, move |store, project| {
            store.admit_scheduled_occurrence(input, project)
        })
        .await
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
    ) -> Result<(), RuntimeError> {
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

    /// Creates the task with its own copy of the instruction, its wake, and the occurrence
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
