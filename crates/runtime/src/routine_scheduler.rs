use hull_core::{
    IntervalLimit, NextDue, NominalScheduledOccurrenceKey, OccurrenceResolution,
    OccurrenceResolutionError, Recurrence, RoutineDefinition, Timestamp,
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
            local, zone_name, ..
        } => {
            let database = TimeZoneDatabase::bundled();
            let zone = match database.get(zone_name) {
                Ok(zone) if !zone.is_unknown() => zone,
                Ok(_) => return resolution_error(OccurrenceResolutionError::ForbiddenUnknownZone),
                Err(_) if database.is_definitively_empty() => {
                    return resolution_error(OccurrenceResolutionError::MissingTzdata);
                }
                Err(_) => return resolution_error(OccurrenceResolutionError::UnknownZone),
            };
            let ambiguous = zone.to_ambiguous_zoned_datetime(*local);
            match ambiguous.offset() {
                AmbiguousOffset::Gap { .. } => OccurrenceResolution::SkippedGap {
                    local: *local,
                    zone_name: zone_name.clone(),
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
/// The monthly scan crosses short months without moving the chosen day.
/// One-off deadlines remain visible when overdue so the scheduler can apply its catch-up policy.
#[must_use]
pub(crate) fn next_due(definition: &RoutineDefinition, scheduled_at: Timestamp) -> Option<NextDue> {
    project(
        &definition.recurrence,
        definition.runs_started,
        scheduled_at,
        definition.id,
        definition.revision,
    )
}

/// The editor and the scheduler share the same first slot and skipped-slot cursor.
#[must_use]
pub fn routine_preview(
    recurrence: &Recurrence,
    started: u32,
    now: Timestamp,
    original: Option<&RoutineDefinition>,
) -> Option<Timestamp> {
    let mut due = if let Some(old) = original.filter(|old| old.recurrence.same_cadence(recurrence))
        && (old.next_due.is_some() || &old.recurrence == recurrence)
    {
        old.next_due.clone()?
    } else {
        project(
            recurrence,
            started,
            now,
            hull_core::RoutineId::from_uuid(uuid::Uuid::nil()),
            hull_core::RoutineRevision::FIRST,
        )?
    };
    loop {
        if let Some(at) = due.resolved_at {
            return allowed(recurrence, started, at).then_some(at);
        }
        let NominalScheduledOccurrenceKey::Recurring {
            routine,
            revision,
            local,
            zone_name,
        } = due.nominal
        else {
            return None;
        };
        let date = recurrence.calendar_date(local.date().tomorrow().ok()?)?;
        due = projection(
            recurrence,
            started,
            NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local: date.to_datetime(local.time()),
                zone_name,
            },
        )?;
    }
}

fn allowed(recurrence: &Recurrence, started: u32, at: Timestamp) -> bool {
    match recurrence.limit() {
        IntervalLimit::Never => true,
        IntervalLimit::Runs(n) => started < n,
        IntervalLimit::Until(end) => at <= end,
    }
}

fn projection(
    recurrence: &Recurrence,
    started: u32,
    nominal: NominalScheduledOccurrenceKey,
) -> Option<NextDue> {
    let resolved_at = match resolve_nominal(&nominal) {
        OccurrenceResolution::Resolved { scheduled_for, .. }
            if allowed(recurrence, started, scheduled_for) =>
        {
            Some(scheduled_for)
        }
        OccurrenceResolution::SkippedGap { .. } => None,
        _ => return None,
    };
    Some(NextDue {
        nominal,
        resolved_at,
    })
}

fn project(
    recurrence: &Recurrence,
    started: u32,
    scheduled_at: Timestamp,
    routine: hull_core::RoutineId,
    revision: hull_core::RoutineRevision,
) -> Option<NextDue> {
    if matches!(recurrence.limit(),IntervalLimit::Runs(n) if started>=n) {
        return None;
    }
    let nominal = match recurrence {
        Recurrence::Interval { .. } => NominalScheduledOccurrenceKey::OneOff {
            routine,
            revision,
            at: recurrence.interval_slot(scheduled_at, started)?,
        },
        Recurrence::OneOff { at } => NominalScheduledOccurrenceKey::OneOff {
            routine,
            revision,
            at: *at,
        },
        Recurrence::Daily { at_local, zone, .. }
        | Recurrence::Weekly { at_local, zone, .. }
        | Recurrence::Monthly { at_local, zone, .. } => {
            let timezone = TimeZoneDatabase::bundled().get(zone.name()).ok()?;
            let local_now = scheduled_at.as_utc().to_zoned_datetime(timezone).datetime();
            let mut from = local_now.date();
            loop {
                let date = recurrence.calendar_date(from)?;
                let local = date.to_datetime(*at_local);
                let key = NominalScheduledOccurrenceKey::Recurring {
                    routine,
                    revision,
                    local,
                    zone_name: zone.name().to_owned(),
                };
                if local >= local_now
                    && !matches!(resolve_nominal(&key),OccurrenceResolution::Resolved{scheduled_for,..} if scheduled_for<scheduled_at)
                {
                    break key;
                }
                from = date.tomorrow().ok()?;
            }
        }
    };
    projection(recurrence, started, nominal)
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
        OccurrenceResolution::SkippedGap { local, zone_name } => {
            let database = TimeZoneDatabase::bundled();
            let Ok(zone) = database.get(zone_name) else {
                return false;
            };
            if zone.is_unknown() {
                return false;
            }
            now.as_utc().to_zoned_datetime(zone).datetime() >= *local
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
            projection(&definition.recurrence, definition.runs_started, nominal)
        }
    }
}

/// Returns the next nominal civil key without converting the recurrence to elapsed UTC days.
#[must_use]
pub(crate) fn next_nominal_key(
    definition: &RoutineDefinition,
    current: &NominalScheduledOccurrenceKey,
) -> Option<NominalScheduledOccurrenceKey> {
    // Absolute instants already have a unique (routine, revision, timestamp) key.
    if let NominalScheduledOccurrenceKey::OneOff { at, .. } = current
        && matches!(definition.recurrence, Recurrence::Interval { .. })
    {
        let after = Timestamp::from_utc(
            at.as_utc()
                .checked_add(jiff::SignedDuration::from_nanos(1))
                .ok()?,
        )?;
        return next_due(definition, after).map(|due| due.nominal);
    }
    let NominalScheduledOccurrenceKey::Recurring {
        routine,
        revision,
        local,
        zone_name,
    } = current
    else {
        return None;
    };
    if *routine != definition.id || *revision != definition.revision {
        return None;
    }
    let (at_local, zone) = match &definition.recurrence {
        Recurrence::OneOff { .. } | Recurrence::Interval { .. } => return None,
        Recurrence::Daily { at_local, zone, .. }
        | Recurrence::Weekly { at_local, zone, .. }
        | Recurrence::Monthly { at_local, zone, .. } => (*at_local, zone),
    };
    if zone.name() != zone_name {
        return None;
    }
    let date = definition
        .recurrence
        .calendar_date(local.date().tomorrow().ok()?)?;
    Some(NominalScheduledOccurrenceKey::Recurring {
        routine: *routine,
        revision: *revision,
        local: date.to_datetime(at_local),
        zone_name: zone_name.clone(),
    })
}

fn resolved(value: &jiff::ZonedDateTime) -> OccurrenceResolution {
    let Some(scheduled_for) = Timestamp::from_utc(value.timestamp()) else {
        return resolution_error(OccurrenceResolutionError::TimestampOutOfRange);
    };
    OccurrenceResolution::Resolved {
        scheduled_for,
        offset_seconds: value.offset().seconds(),
    }
}

fn resolution_error(reason: OccurrenceResolutionError) -> OccurrenceResolution {
    OccurrenceResolution::Error { reason }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ProjectId, RoutineId, RoutineRevision, ValidatedZone};

    fn recurring_key(local: jiff::civil::DateTime) -> NominalScheduledOccurrenceKey {
        NominalScheduledOccurrenceKey::Recurring {
            routine: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            local,
            zone_name: "America/New_York".to_owned(),
        }
    }

    #[test]
    fn resolves_fold_to_the_earlier_instant_and_records_gap_without_an_instant() {
        let fold = recurring_key(jiff::civil::date(2024, 11, 3).at(1, 30, 0, 0));
        let gap = recurring_key(jiff::civil::date(2024, 3, 10).at(2, 30, 0, 0));
        assert!(matches!(
            resolve_nominal(&fold),
            OccurrenceResolution::Resolved {
                offset_seconds: -14_400,
                ..
            }
        ));
        let skipped = resolve_nominal(&gap);
        assert!(matches!(skipped, OccurrenceResolution::SkippedGap { .. }));
        // A skipped time becomes due only after the nominal local time.
        for (now, due) in [
            ("2024-03-10T06:59:00Z", false),
            ("2024-03-10T07:31:00Z", true),
        ] {
            let now = Timestamp::from_utc(now.parse().unwrap()).unwrap();
            assert_eq!(is_due(&gap, &skipped, now), due);
        }
    }

    fn routine_definition(recurrence: Recurrence) -> RoutineDefinition {
        RoutineDefinition {
            runs_started: 0,
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: hull_core::Scope::of_project(ProjectId::new()),
            target: hull_core::SeatId::new(),
            work: hull_core::PinnedRoutineWork {
                outcome: "outcome".to_owned(),
                done_condition: Some("done".to_owned()),
                instruction: "Review the work".into(),
            },
            recurrence,
            enabled: true,
            missed_policy: hull_core::MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
            report_requested: false,
        }
    }

    #[test]
    fn monthly_projection_skips_short_months_and_keeps_local_time() {
        let definition = routine_definition(Recurrence::Monthly {
            repeat: Default::default(),
            day_of_month: 31,
            at_local: jiff::civil::time(9, 30, 0, 0),
            zone: ValidatedZone::parse("America/Los_Angeles").unwrap(),
        });
        let now = Timestamp::from_utc("2026-01-01T00:00:00Z".parse().unwrap()).unwrap();
        let january = next_due(&definition, now).unwrap();
        assert_eq!(
            january.resolved_at.unwrap().as_utc(),
            "2026-01-31T17:30:00Z".parse::<jiff::Timestamp>().unwrap()
        );
        let march = following_due(
            &definition,
            &january.nominal,
            &resolve_nominal(&january.nominal),
        )
        .unwrap();
        assert_eq!(
            march.resolved_at.unwrap().as_utc(),
            "2026-03-31T16:30:00Z".parse::<jiff::Timestamp>().unwrap()
        );
        assert_eq!(
            next_due(
                &definition,
                Timestamp::from_utc("2026-02-01T00:00:00Z".parse().unwrap()).unwrap()
            ),
            Some(march)
        );
    }
}
