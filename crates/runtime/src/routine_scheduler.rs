use hull_core::{
    IANA_TZDATA_REVISION, NextDue, NominalScheduledOccurrenceKey, OccurrenceResolution,
    OccurrenceResolutionError, Recurrence, RoutineDefinition, Timestamp, ValidatedZone,
};
use jiff::tz::{AmbiguousOffset, TimeZoneDatabase};

/// Resolves one persisted nominal key using Hull's frozen bundled timezone rules.
#[must_use]
pub(crate) fn resolve_nominal(key: &NominalScheduledOccurrenceKey) -> OccurrenceResolution {
    match key {
        NominalScheduledOccurrenceKey::OneOff { at, .. } => OccurrenceResolution::Resolved {
            scheduled_for: *at,
            offset_seconds: 0,
        },
        NominalScheduledOccurrenceKey::Recurring {
            local,
            zone_name,
            tzdata_revision,
            ..
        } => {
            if tzdata_revision != IANA_TZDATA_REVISION {
                return resolution_error(OccurrenceResolutionError::InvalidTzdataRevision);
            }
            let database = TimeZoneDatabase::bundled();
            let zone = match database.get(zone_name) {
                Ok(zone) if !zone.is_unknown() => zone,
                Ok(_) => return resolution_error(OccurrenceResolutionError::ForbiddenUnknownZone),
                Err(_) if database.is_definitively_empty() => {
                    return resolution_error(OccurrenceResolutionError::MissingTzdata);
                }
                Err(_) => return resolution_error(OccurrenceResolutionError::UnknownZone),
            };
            let ambiguous = zone.to_ambiguous_zoned(*local);
            match ambiguous.offset() {
                AmbiguousOffset::Gap { .. } => OccurrenceResolution::SkippedGap {
                    local: *local,
                    zone_name: zone_name.clone(),
                    tzdata_revision: tzdata_revision.clone(),
                },
                AmbiguousOffset::Fold { .. } => ambiguous.earlier().map_or_else(
                    |_| resolution_error(OccurrenceResolutionError::TimestampOutOfRange),
                    |value| resolved(&value),
                ),
                AmbiguousOffset::Unambiguous { .. } => ambiguous.unambiguous().map_or_else(
                    |_| resolution_error(OccurrenceResolutionError::TimestampOutOfRange),
                    |value| resolved(&value),
                ),
            }
        }
    }
}

/// Projects the first nominal recurrence at or after a frozen evaluation instant.
///
/// The scan is bounded to eight civil dates, enough to cover every supported weekly pattern.
/// One-off deadlines remain visible when overdue so the scheduler can apply its catch-up policy.
#[must_use]
pub(crate) fn next_due(definition: &RoutineDefinition, scheduled_at: Timestamp) -> Option<NextDue> {
    let nominal = match &definition.recurrence {
        Recurrence::OneOff { at } => NominalScheduledOccurrenceKey::OneOff {
            routine: definition.id,
            revision: definition.revision,
            at: *at,
        },
        Recurrence::Daily { at_local, zone } => {
            find_recurring_nominal(definition, scheduled_at, *at_local, zone, None)?
        }
        Recurrence::Weekly {
            weekdays,
            at_local,
            zone,
        } => find_recurring_nominal(definition, scheduled_at, *at_local, zone, Some(weekdays))?,
    };
    let resolved_at = match resolve_nominal(&nominal) {
        OccurrenceResolution::Resolved { scheduled_for, .. } => Some(scheduled_for),
        OccurrenceResolution::SkippedGap { .. } | OccurrenceResolution::Error { .. } => None,
    };
    Some(NextDue {
        nominal,
        resolved_at,
    })
}

/// Returns whether a persisted nominal key is due at the captured instant.
#[must_use]
pub(crate) fn is_due(
    key: &NominalScheduledOccurrenceKey,
    resolution: &OccurrenceResolution,
    now: Timestamp,
) -> bool {
    let resolution_is_due = match resolution {
        OccurrenceResolution::Resolved { scheduled_for, .. } => *scheduled_for <= now,
        OccurrenceResolution::SkippedGap {
            local,
            zone_name,
            tzdata_revision,
        } => {
            if tzdata_revision != IANA_TZDATA_REVISION {
                return false;
            }
            let database = TimeZoneDatabase::bundled();
            let Ok(zone) = database.get(zone_name) else {
                return false;
            };
            if zone.is_unknown() {
                return false;
            }
            timestamp_to_jiff(now)
                .is_some_and(|instant| instant.to_zoned(zone).datetime() >= *local)
        }
        OccurrenceResolution::Error { .. } => false,
    };
    let key_is_due = match key {
        NominalScheduledOccurrenceKey::OneOff { at, .. } => *at <= now,
        NominalScheduledOccurrenceKey::Recurring { .. } => true,
    };
    resolution_is_due && key_is_due
}

/// Computes the next stored projection without expanding recurrence in the application layer.
#[must_use]
pub(crate) fn following_due(
    definition: &RoutineDefinition,
    current: &NominalScheduledOccurrenceKey,
    resolution: &OccurrenceResolution,
) -> Option<NextDue> {
    match resolution {
        OccurrenceResolution::Error { .. } => None,
        OccurrenceResolution::Resolved { .. } | OccurrenceResolution::SkippedGap { .. } => {
            let nominal = next_nominal_key(definition, current)?;
            let resolved_at = match resolve_nominal(&nominal) {
                OccurrenceResolution::Resolved { scheduled_for, .. } => Some(scheduled_for),
                OccurrenceResolution::SkippedGap { .. } | OccurrenceResolution::Error { .. } => {
                    None
                }
            };
            Some(NextDue {
                nominal,
                resolved_at,
            })
        }
    }
}

/// Returns the next nominal civil key without converting the recurrence to elapsed UTC days.
#[must_use]
pub(crate) fn next_nominal_key(
    definition: &RoutineDefinition,
    current: &NominalScheduledOccurrenceKey,
) -> Option<NominalScheduledOccurrenceKey> {
    let NominalScheduledOccurrenceKey::Recurring {
        routine,
        revision,
        local,
        zone_name,
        tzdata_revision,
    } = current
    else {
        return None;
    };
    if *routine != definition.id || *revision != definition.revision {
        return None;
    }
    let (at_local, zone, weekdays) = match &definition.recurrence {
        Recurrence::OneOff { .. } => return None,
        Recurrence::Daily { at_local, zone } => (*at_local, zone, None),
        Recurrence::Weekly {
            weekdays,
            at_local,
            zone,
        } => (*at_local, zone, Some(weekdays.as_slice())),
    };
    if zone.name() != zone_name || zone.tzdata_revision() != tzdata_revision {
        return None;
    }
    let mut date = local.date();
    for _ in 0..7 {
        date = date.tomorrow().ok()?;
        if weekdays.is_none_or(|days| days.contains(&date.weekday())) {
            return Some(NominalScheduledOccurrenceKey::Recurring {
                routine: *routine,
                revision: *revision,
                local: date.to_datetime(at_local),
                zone_name: zone_name.clone(),
                tzdata_revision: tzdata_revision.clone(),
            });
        }
    }
    None
}

fn timestamp_to_jiff(value: Timestamp) -> Option<jiff::Timestamp> {
    jiff::Timestamp::new(
        value.as_utc().timestamp(),
        value.as_utc().timestamp_subsec_nanos().cast_signed(),
    )
    .ok()
}

fn find_recurring_nominal(
    definition: &RoutineDefinition,
    scheduled_at: Timestamp,
    at_local: jiff::civil::Time,
    zone: &ValidatedZone,
    weekdays: Option<&[jiff::civil::Weekday]>,
) -> Option<NominalScheduledOccurrenceKey> {
    let database = TimeZoneDatabase::bundled();
    let timezone = database.get(zone.name()).ok()?;
    if timezone.is_unknown() || zone.tzdata_revision() != IANA_TZDATA_REVISION {
        return None;
    }
    let instant = jiff::Timestamp::new(
        scheduled_at.as_utc().timestamp(),
        scheduled_at.as_utc().timestamp_subsec_nanos().cast_signed(),
    )
    .ok()?;
    let local_now = instant.to_zoned(timezone.clone()).datetime();
    let mut date = local_now.date();
    for day in 0..8 {
        if day > 0 {
            date = date.tomorrow().ok()?;
        }
        let local = date.to_datetime(at_local);
        if local < local_now || weekdays.is_some_and(|days| !days.contains(&date.weekday())) {
            continue;
        }
        let candidate = NominalScheduledOccurrenceKey::Recurring {
            routine: definition.id,
            revision: definition.revision,
            local,
            zone_name: zone.name().to_owned(),
            tzdata_revision: zone.tzdata_revision().to_owned(),
        };
        if let OccurrenceResolution::Resolved { scheduled_for, .. } = resolve_nominal(&candidate)
            && scheduled_for < scheduled_at
        {
            continue;
        }
        return Some(candidate);
    }
    None
}

fn resolved(value: &jiff::Zoned) -> OccurrenceResolution {
    let jiff_timestamp = value.timestamp();
    let Some(utc) = chrono::DateTime::from_timestamp(
        jiff_timestamp.as_second(),
        jiff_timestamp.subsec_nanosecond().cast_unsigned(),
    ) else {
        return resolution_error(OccurrenceResolutionError::TimestampOutOfRange);
    };
    OccurrenceResolution::Resolved {
        scheduled_for: Timestamp::from_utc(utc),
        offset_seconds: value.offset().seconds(),
    }
}

fn resolution_error(reason: OccurrenceResolutionError) -> OccurrenceResolution {
    OccurrenceResolution::Error { reason }
}

#[cfg(test)]
mod tests {
    
    










}
