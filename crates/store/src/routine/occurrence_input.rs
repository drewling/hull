//! Immutable occurrence command input validation shared by admission.
//!
//! This module validates caller payloads only. Store transactions still recheck the
//! current routine revision, linked work and control state in the parent module.

use super::{AdmitScheduledOccurrenceInput, Occurrence, StoreError};
use hull_core::{
    NominalScheduledOccurrenceKey, OccurrenceDisposition, OccurrenceKey, OccurrenceTiming,
    RoutineDefinition,
};

pub(super) fn validate_run_now_occurrence(
    occurrence: &Occurrence,
) -> Result<hull_core::CommandId, StoreError> {
    let OccurrenceKey::RunNow { command } = occurrence.key else {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    };
    if occurrence.disposition != OccurrenceDisposition::Pending
        || occurrence.task.is_none()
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
    if let Some(occurrence) = &input.occurrence {
        let (
            OccurrenceKey::Scheduled(key),
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
        ) = (&occurrence.key, &occurrence.timing)
        else {
            return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
        };
        if occurrence.disposition != OccurrenceDisposition::Pending
            || occurrence.task.is_none()
            || occurrence.run.is_some()
            || *scheduled_for > occurrence.created_at
            || !nominal_key_precedes_or_matches(&input.expected_due.nominal, key)
            || (key == &input.expected_due.nominal
                && input.expected_due.resolved_at != Some(*scheduled_for))
        {
            return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
        }
        occurrence.validate().map_err(|source| {
            StoreError::caused(
                StoreError::Routine(crate::RoutineErrorKind::Invalid),
                source,
            )
        })?;
    }
    match (&input.expected_due.nominal, &input.following_due) {
        (_, None) => Ok(()),
        (_, Some(next)) if nominal_key_precedes(&input.expected_due.nominal, &next.nominal) => {
            Ok(())
        }
        _ => Err(StoreError::Routine(crate::RoutineErrorKind::Invalid)),
    }
}

pub(super) fn validate_scheduled_occurrence_definition(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> Result<(), StoreError> {
    let last_due = match &input.occurrence {
        Some(Occurrence {
            key: OccurrenceKey::Scheduled(key),
            ..
        }) => key,
        Some(_) => return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid)),
        None => &input.expected_due.nominal,
    };
    let following_matches = input.following_due.as_ref().is_none_or(|next| {
        nominal_key_precedes(last_due, &next.nominal)
            && scheduled_nominal_matches(&next.nominal, definition)
    });
    let within_limit = match definition.recurrence.limit() {
        hull_core::IntervalLimit::Runs(n)=>definition.runs_started<n,
        hull_core::IntervalLimit::Until(end)=>input.occurrence.as_ref().is_none_or(|occurrence| {
            matches!(occurrence.timing,OccurrenceTiming::Scheduled { resolution: hull_core::OccurrenceResolution::Resolved {scheduled_for,..}} if scheduled_for<=end)
        }),
        hull_core::IntervalLimit::Never=>true,
    };
    // The scheduler truncates calendar projections only at an inclusive end date.
    let truncated = input.following_due.is_none()
        && definition.recurrence.calendar().is_some()
        && !matches!(
            definition.recurrence.limit(),
            hull_core::IntervalLimit::Until(_)
        );
    if truncated
        || !within_limit
        || !scheduled_nominal_matches(&input.expected_due.nominal, definition)
        || !scheduled_nominal_matches(last_due, definition)
        || !following_matches
    {
        return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
    }
    Ok(())
}

fn scheduled_nominal_matches(
    key: &NominalScheduledOccurrenceKey,
    definition: &RoutineDefinition,
) -> bool {
    match (&definition.recurrence, key) {
        (
            hull_core::Recurrence::Interval { .. },
            NominalScheduledOccurrenceKey::OneOff {
                at,
                routine,
                revision,
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && definition
                    .recurrence
                    .interval_slot(*at, definition.runs_started)
                    == Some(*at)
        }
        (
            hull_core::Recurrence::OneOff { at },
            NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision,
                at: key_at,
            },
        ) => *at == *key_at && *routine == definition.id && *revision == definition.revision,
        (
            hull_core::Recurrence::Daily { at_local, zone, .. }
            | hull_core::Recurrence::Weekly { at_local, zone, .. }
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
