//! Immutable occurrence command inputs shared by admission and exact replay.
//!
//! This module validates caller payloads only. Store transactions still recheck the
//! current routine revision, linked work and control state in the parent module.

use super::{AdmitScheduledOccurrenceInput, RunRoutineNowInput, StoreError, payload_hash};
use hull_core::{
    NominalScheduledOccurrenceKey, OccurrenceDisposition, OccurrenceKey, OccurrenceTiming,
    RoutineDefinition,
};

const MAX_SCHEDULED_HISTORY_ROWS: usize = 128;

pub(super) fn scheduled_occurrence_payload_hash(
    input: &AdmitScheduledOccurrenceInput,
) -> Result<hull_core::ContentHash, StoreError> {
    payload_hash(
        "admit_scheduled_occurrence_v1",
        &(
            input.routine,
            input.expected_revision,
            &input.expected_due,
            &input.following_due,
            input.scheduled_at,
            &input.occurrence,
            &input.history,
        ),
    )
}

pub(super) fn run_now_payload_hash(
    input: &RunRoutineNowInput,
) -> Result<hull_core::ContentHash, StoreError> {
    payload_hash(
        "run_routine_now_v1",
        &(
            input.routine,
            input.expected_revision,
            input.requested_at,
            &input.occurrence,
            &input.title,
        ),
    )
}

pub(super) fn validate_run_now_occurrence(input: &RunRoutineNowInput) -> Result<(), StoreError> {
    let occurrence = &input.occurrence;
    if occurrence.routine != input.routine
        || occurrence.routine_revision != input.expected_revision
        || occurrence.key
            != (OccurrenceKey::RunNow {
                command: input.command_id,
            })
        || occurrence.timing
            != (OccurrenceTiming::RunNow {
                requested_at: input.requested_at,
            })
        || occurrence.disposition != OccurrenceDisposition::Pending
        || occurrence.task.is_none()
        || occurrence.obligation.is_none()
        || occurrence.wake.is_none()
        || occurrence.run.is_some()
    {
        return Err(StoreError::InvalidRoutine);
    }
    occurrence
        .validate()
        .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))
}

fn validate_scheduled_history(
    input: &AdmitScheduledOccurrenceInput,
    anchor_key: &NominalScheduledOccurrenceKey,
) -> Result<(), StoreError> {
    for (index, record) in input.history.iter().enumerate() {
        let occurrence = &record.occurrence;
        let OccurrenceKey::Scheduled(key) = &occurrence.key else {
            return Err(StoreError::InvalidRoutine);
        };
        if record.command_id == input.command_id
            || occurrence.id == input.occurrence.id
            || occurrence.routine != input.routine
            || occurrence.routine_revision != input.expected_revision
            || !nominal_key_precedes(key, anchor_key)
            || input.history[..index].iter().any(|prior| {
                prior.command_id == record.command_id
                    || prior.occurrence.id == occurrence.id
                    || prior.occurrence.key == occurrence.key
            })
        {
            return Err(StoreError::InvalidRoutine);
        }
        match &occurrence.disposition {
            OccurrenceDisposition::Coalesced { into, covered, .. }
                if *into == input.occurrence.id
                    && nominal_key_precedes_or_matches(
                        &input.expected_due.nominal,
                        &covered.first,
                    )
                    && nominal_key_precedes(&covered.last, anchor_key) => {}
            OccurrenceDisposition::Skipped {
                reason:
                    hull_core::SkipReason::DstGap
                    | hull_core::SkipReason::RoutinePaused
                    | hull_core::SkipReason::SupersededByCatchUp,
            } => {}
            _ => return Err(StoreError::InvalidRoutine),
        }
        occurrence
            .validate()
            .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))?;
    }
    Ok(())
}

fn nominal_key_precedes_or_matches(
    left: &NominalScheduledOccurrenceKey,
    right: &NominalScheduledOccurrenceKey,
) -> bool {
    left == right || nominal_key_precedes(left, right)
}

fn nominal_key_precedes(
    left: &NominalScheduledOccurrenceKey,
    right: &NominalScheduledOccurrenceKey,
) -> bool {
    match (left, right) {
        (
            NominalScheduledOccurrenceKey::OneOff {
                routine: left_id,
                at: left_at,
                ..
            },
            NominalScheduledOccurrenceKey::OneOff {
                routine: right_id,
                at: right_at,
                ..
            },
        ) => left_id == right_id && left_at < right_at,
        (
            NominalScheduledOccurrenceKey::Recurring {
                routine: left_id,
                revision: left_revision,
                local: left_local,
                zone_name: left_zone,
                tzdata_revision: left_tzdata,
            },
            NominalScheduledOccurrenceKey::Recurring {
                routine: right_id,
                revision: right_revision,
                local: right_local,
                zone_name: right_zone,
                tzdata_revision: right_tzdata,
            },
        ) => {
            left_id == right_id
                && left_revision == right_revision
                && left_zone == right_zone
                && left_tzdata == right_tzdata
                && left_local < right_local
        }
        _ => false,
    }
}

pub(super) fn validate_scheduled_occurrence_input(
    input: &AdmitScheduledOccurrenceInput,
) -> Result<(), StoreError> {
    let occurrence = &input.occurrence;
    let key = match &occurrence.key {
        OccurrenceKey::Scheduled(key) => key,
        OccurrenceKey::RunNow { .. } => return Err(StoreError::InvalidRoutine),
    };
    if occurrence.routine != input.routine
        || occurrence.routine_revision != input.expected_revision
        || (key != &input.expected_due.nominal && input.history.is_empty())
        || occurrence.run.is_some()
        || input.history.len() > MAX_SCHEDULED_HISTORY_ROWS
    {
        return Err(StoreError::InvalidRoutine);
    }
    match (&occurrence.timing, &occurrence.disposition) {
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Pending,
        ) if *scheduled_for <= input.scheduled_at
            && (key != &input.expected_due.nominal
                || input.expected_due.resolved_at == Some(*scheduled_for))
            && occurrence.task.is_some()
            && occurrence.obligation.is_some()
            && occurrence.wake.is_some() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ActiveOccurrence,
            },
        ) if *scheduled_for <= input.scheduled_at
            && (key != &input.expected_due.nominal
                || input.expected_due.resolved_at == Some(*scheduled_for))
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::SkippedGap { .. },
            },
            OccurrenceDisposition::Skipped {
                reason: hull_core::SkipReason::DstGap,
            },
        ) if matches!(key, NominalScheduledOccurrenceKey::Recurring { .. })
            && (key != &input.expected_due.nominal || input.expected_due.resolved_at.is_none())
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Skipped {
                reason:
                    hull_core::SkipReason::SupersededByCatchUp | hull_core::SkipReason::RoutinePaused,
            },
        ) if *scheduled_for <= input.scheduled_at
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Error { .. },
            },
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ResolutionError,
            },
        ) if (key != &input.expected_due.nominal || input.expected_due.resolved_at.is_none())
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        _ => return Err(StoreError::InvalidRoutine),
    }
    match (&input.expected_due.nominal, &input.following_due) {
        (NominalScheduledOccurrenceKey::OneOff { .. }, None) => {}
        (NominalScheduledOccurrenceKey::Recurring { local, .. }, Some(next)) => {
            let next_key = match &next.nominal {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::InvalidRoutine);
                }
            };
            if next_key <= local {
                return Err(StoreError::InvalidRoutine);
            }
        }
        _ => return Err(StoreError::InvalidRoutine),
    }
    occurrence
        .validate()
        .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))?;
    validate_scheduled_history(input, key)
}

pub(super) fn validate_scheduled_occurrence_definition(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> Result<(), StoreError> {
    let OccurrenceKey::Scheduled(anchor_key) = &input.occurrence.key else {
        return Err(StoreError::InvalidRoutine);
    };
    if !scheduled_nominal_matches(&input.expected_due.nominal, definition)
        || !scheduled_nominal_matches(anchor_key, definition)
        || input.history.iter().any(|record| {
            let OccurrenceKey::Scheduled(key) = &record.occurrence.key else {
                return true;
            };
            !scheduled_nominal_matches(key, definition)
        })
    {
        return Err(StoreError::InvalidRoutine);
    }
    validate_following_due(input, definition)
}

fn scheduled_nominal_matches(
    key: &NominalScheduledOccurrenceKey,
    definition: &RoutineDefinition,
) -> bool {
    match (&definition.recurrence, key) {
        (
            hull_core::Recurrence::OneOff { at },
            NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision,
                at: key_at,
            },
        ) => *at == *key_at && *routine == definition.id && *revision == definition.revision,
        (
            hull_core::Recurrence::Daily { at_local, zone },
            NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local,
                zone_name,
                tzdata_revision,
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && local.time() == *at_local
                && zone.name() == zone_name
                && zone.tzdata_revision() == tzdata_revision
        }
        (
            hull_core::Recurrence::Weekly {
                weekdays,
                at_local,
                zone,
            },
            NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local,
                zone_name,
                tzdata_revision,
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && local.time() == *at_local
                && weekdays.contains(&local.date().weekday())
                && zone.name() == zone_name
                && zone.tzdata_revision() == tzdata_revision
        }
        _ => false,
    }
}

fn validate_following_due(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> Result<(), StoreError> {
    let OccurrenceKey::Scheduled(key) = &input.occurrence.key else {
        return Err(StoreError::InvalidRoutine);
    };
    match (&definition.recurrence, &input.following_due) {
        (hull_core::Recurrence::OneOff { .. }, None) => Ok(()),
        (hull_core::Recurrence::Daily { at_local, zone }, Some(next)) => {
            let NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local: next_local,
                zone_name,
                tzdata_revision,
            } = &next.nominal
            else {
                return Err(StoreError::InvalidRoutine);
            };
            let current_local = match key {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::InvalidRoutine);
                }
            };
            if *routine != definition.id
                || *revision != definition.revision
                || next_local <= current_local
                || next_local.time() != *at_local
                || zone.name() != zone_name
                || zone.tzdata_revision() != tzdata_revision
            {
                return Err(StoreError::InvalidRoutine);
            }
            Ok(())
        }
        (
            hull_core::Recurrence::Weekly {
                weekdays,
                at_local,
                zone,
            },
            Some(next),
        ) => {
            let NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local: next_local,
                zone_name,
                tzdata_revision,
            } = &next.nominal
            else {
                return Err(StoreError::InvalidRoutine);
            };
            let current_local = match key {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::InvalidRoutine);
                }
            };
            if *routine != definition.id
                || *revision != definition.revision
                || next_local <= current_local
                || next_local.time() != *at_local
                || !weekdays.contains(&next_local.date().weekday())
                || zone.name() != zone_name
                || zone.tzdata_revision() != tzdata_revision
            {
                return Err(StoreError::InvalidRoutine);
            }
            Ok(())
        }
        _ => Err(StoreError::InvalidRoutine),
    }
}
