//! Immutable occurrence command input validation shared by admission.
//!
//! This module validates caller payloads only. Store transactions still recheck the
//! current routine revision, linked work and control state in the parent module.

use super::{AdmitScheduledOccurrenceInput, Occurrence, StoreError};
use hull_core::{
    NominalScheduledOccurrenceKey, OccurrenceDisposition, OccurrenceKey, OccurrenceTiming,
    RoutineDefinition,
};

const MAX_SCHEDULED_HISTORY_ROWS: usize = 128;

pub(super) fn validate_run_now_occurrence(
    occurrence: &Occurrence,
) -> Result<hull_core::CommandId, StoreError> {
    let OccurrenceKey::RunNow { command } = occurrence.key else {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    };
    if occurrence.disposition != OccurrenceDisposition::Pending
        || occurrence.task.is_none()
        || occurrence.wake.is_none()
        || occurrence.run.is_some()
    {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    }
    occurrence.validate().map_err(|source| {
        StoreError::caused(
            StoreError::Routine(crate::RoutineErrorKind::Invalid),
            source,
        )
    })?;
    Ok(command)
}

fn validate_scheduled_history(
    input: &AdmitScheduledOccurrenceInput,
    anchor_key: &NominalScheduledOccurrenceKey,
) -> Result<(), StoreError> {
    for (index, occurrence) in input.history.iter().enumerate() {
        let OccurrenceKey::Scheduled(key) = &occurrence.key else {
            return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
        };
        if occurrence.id == input.occurrence.id
            || occurrence.routine != input.occurrence.routine
            || occurrence.routine_revision != input.occurrence.routine_revision
            || !nominal_key_precedes(key, anchor_key)
            || input.history[..index]
                .iter()
                .any(|prior| prior.id == occurrence.id || prior.key == occurrence.key)
        {
            return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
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
            _ => return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid)),
        }
        occurrence.validate().map_err(|source| {
            StoreError::caused(
                StoreError::Routine(crate::RoutineErrorKind::Invalid),
                source,
            )
        })?;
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
            },
            NominalScheduledOccurrenceKey::Recurring {
                routine: right_id,
                revision: right_revision,
                local: right_local,
                zone_name: right_zone,
            },
        ) => {
            left_id == right_id
                && left_revision == right_revision
                && left_zone == right_zone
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
        OccurrenceKey::RunNow { .. } => {
            return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
        }
    };
    if occurrence.run.is_some() || input.history.len() > MAX_SCHEDULED_HISTORY_ROWS {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    }
    match (&occurrence.timing, &occurrence.disposition) {
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Pending,
        ) if *scheduled_for <= occurrence.created_at
            && (key != &input.expected_due.nominal
                || input.expected_due.resolved_at == Some(*scheduled_for))
            && occurrence.task.is_some()
            && occurrence.wake.is_some() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ActiveOccurrence,
            },
        ) if *scheduled_for <= occurrence.created_at
            && (key != &input.expected_due.nominal
                || input.expected_due.resolved_at == Some(*scheduled_for))
            && occurrence.task.is_none()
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
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Skipped {
                reason:
                    hull_core::SkipReason::SupersededByCatchUp | hull_core::SkipReason::RoutinePaused,
            },
        ) if *scheduled_for <= occurrence.created_at
            && occurrence.task.is_none()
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
            && occurrence.wake.is_none() => {}
        _ => return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid)),
    }
    match (&input.expected_due.nominal, &input.following_due) {
        (NominalScheduledOccurrenceKey::OneOff { .. }, None) => {}
        (NominalScheduledOccurrenceKey::Recurring { local, .. }, Some(next)) => {
            let next_key = match &next.nominal {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
                }
            };
            if next_key <= local {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
        }
        _ => return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid)),
    }
    occurrence.validate().map_err(|source| {
        StoreError::caused(
            StoreError::Routine(crate::RoutineErrorKind::Invalid),
            source,
        )
    })?;
    validate_scheduled_history(input, key)
}

pub(super) fn validate_scheduled_occurrence_definition(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> Result<(), StoreError> {
    let OccurrenceKey::Scheduled(anchor_key) = &input.occurrence.key else {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    };
    if !scheduled_nominal_matches(&input.expected_due.nominal, definition)
        || !scheduled_nominal_matches(anchor_key, definition)
        || input.history.iter().any(|record| {
            let OccurrenceKey::Scheduled(key) = &record.key else {
                return true;
            };
            !scheduled_nominal_matches(key, definition)
        })
    {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    }
    match (anchor_key, &input.following_due) {
        (NominalScheduledOccurrenceKey::OneOff { .. }, None) => Ok(()),
        (NominalScheduledOccurrenceKey::Recurring { local, .. }, Some(next)) => {
            let NominalScheduledOccurrenceKey::Recurring {
                local: next_local, ..
            } = &next.nominal
            else {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            };
            if next_local <= local || !scheduled_nominal_matches(&next.nominal, definition) {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            Ok(())
        }
        _ => Err(StoreError::Routine(crate::RoutineErrorKind::Invalid)),
    }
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
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && local.time() == *at_local
                && zone.name() == zone_name
        }
        (
            hull_core::Recurrence::Weekly { at_local, zone, .. }
            | hull_core::Recurrence::Monthly { at_local, zone, .. },
            NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local,
                zone_name,
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && local.time() == *at_local
                && definition.recurrence.matches_civil_date(local.date())
                && zone.name() == zone_name
        }
        _ => false,
    }
}
