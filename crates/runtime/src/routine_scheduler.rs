use hull_core::{
    NextDue, NominalScheduledOccurrenceKey, OccurrenceResolution, OccurrenceResolutionError,
    Recurrence, RoutineDefinition, Timestamp, ValidatedZone,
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
            let ambiguous = zone.to_ambiguous_zoned(*local);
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
    let nominal = match &definition.recurrence {
        Recurrence::OneOff { at } => NominalScheduledOccurrenceKey::OneOff {
            routine: definition.id,
            revision: definition.revision,
            at: *at,
        },
        Recurrence::Daily { at_local, zone }
        | Recurrence::Weekly { at_local, zone, .. }
        | Recurrence::Monthly { at_local, zone, .. } => {
            find_recurring_nominal(definition, scheduled_at, *at_local, zone)?
        }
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
        OccurrenceResolution::SkippedGap { local, zone_name } => {
            let database = TimeZoneDatabase::bundled();
            let Ok(zone) = database.get(zone_name) else {
                return false;
            };
            if zone.is_unknown() {
                return false;
            }
            now.as_utc().to_zoned(zone).datetime() >= *local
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
    } = current
    else {
        return None;
    };
    if *routine != definition.id || *revision != definition.revision {
        return None;
    }
    let (at_local, zone) = match &definition.recurrence {
        Recurrence::OneOff { .. } => return None,
        Recurrence::Daily { at_local, zone }
        | Recurrence::Weekly { at_local, zone, .. }
        | Recurrence::Monthly { at_local, zone, .. } => (*at_local, zone),
    };
    if zone.name() != zone_name {
        return None;
    }
    let mut date = local.date();
    for _ in 0..recurring_scan_days(&definition.recurrence) {
        date = date.tomorrow().ok()?;
        if definition.recurrence.matches_civil_date(date) {
            return Some(NominalScheduledOccurrenceKey::Recurring {
                routine: *routine,
                revision: *revision,
                local: date.to_datetime(at_local),
                zone_name: zone_name.clone(),
            });
        }
    }
    None
}

fn recurring_scan_days(recurrence: &Recurrence) -> u8 {
    // A missing day skips that month; the longest gap is 61 civil days.
    if matches!(recurrence, Recurrence::Monthly { .. }) {
        62
    } else {
        7
    }
}

fn find_recurring_nominal(
    definition: &RoutineDefinition,
    scheduled_at: Timestamp,
    at_local: jiff::civil::Time,
    zone: &ValidatedZone,
) -> Option<NominalScheduledOccurrenceKey> {
    let database = TimeZoneDatabase::bundled();
    let timezone = database.get(zone.name()).ok()?;
    if timezone.is_unknown() {
        return None;
    }
    let instant = scheduled_at.as_utc();
    let local_now = instant.to_zoned(timezone.clone()).datetime();
    let mut date = local_now.date();
    for day in 0..=recurring_scan_days(&definition.recurrence) {
        if day > 0 {
            date = date.tomorrow().ok()?;
        }
        let local = date.to_datetime(at_local);
        if local < local_now || !definition.recurrence.matches_civil_date(date) {
            continue;
        }
        let candidate = NominalScheduledOccurrenceKey::Recurring {
            routine: definition.id,
            revision: definition.revision,
            local,
            zone_name: zone.name().to_owned(),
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
    use hull_core::{ProjectId, RoutineId, RoutineRevision};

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
        assert!(matches!(
            resolve_nominal(&gap),
            OccurrenceResolution::SkippedGap { .. }
        ));
    }

    #[test]
    fn preserves_one_off_absolute_deadline_without_timezone_conversion() {
        let at = Timestamp::now();
        let key = NominalScheduledOccurrenceKey::OneOff {
            routine: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            at,
        };
        assert_eq!(
            resolve_nominal(&key),
            OccurrenceResolution::Resolved {
                scheduled_for: at,
                offset_seconds: 0,
            }
        );
    }

    #[test]
    fn dst_gap_becomes_due_only_after_the_nominal_local_time() {
        let key = recurring_key(jiff::civil::date(2024, 3, 10).at(2, 30, 0, 0));
        let resolution = resolve_nominal(&key);
        let before_gap = Timestamp::from_utc("2024-03-10T06:59:00Z".parse().unwrap()).unwrap();
        let after_gap = Timestamp::from_utc("2024-03-10T07:31:00Z".parse().unwrap()).unwrap();

        assert!(matches!(
            resolution,
            OccurrenceResolution::SkippedGap { .. }
        ));
        assert!(!is_due(&key, &resolution, before_gap));
        assert!(is_due(&key, &resolution, after_gap));
    }

    fn routine_definition(recurrence: Recurrence) -> RoutineDefinition {
        RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: hull_core::Scope::new(ProjectId::new(), None, None).unwrap(),
            target: hull_core::SeatId::new(),
            work: hull_core::PinnedRoutineWork {
                outcome: "outcome".to_owned(),
                done_condition: "done".to_owned(),
                payload: hull_core::ArtifactRef {
                    path: hull_core::ProjectRelativePath::new("work/input.json").unwrap(),
                    content_hash: hull_core::ContentHash::sha256(b"input"),
                    media_type: None,
                    integrity_commitment: None,
                },
            },
            recurrence,
            enabled: true,
            missed_policy: hull_core::MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        }
    }

    #[test]
    fn weekly_projection_finds_the_next_selected_civil_day() {
        let zone = ValidatedZone::parse("UTC").unwrap();
        let scheduled_at = Timestamp::from_utc("2026-10-24T09:00:00Z".parse().unwrap()).unwrap();
        let definition = routine_definition(Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Sunday],
            at_local: jiff::civil::time(8, 0, 0, 0),
            zone,
        });
        let due = next_due(&definition, scheduled_at).unwrap();
        assert!(matches!(
            due.nominal,
            NominalScheduledOccurrenceKey::Recurring { local, .. }
                if local.date() == jiff::civil::date(2026, 10, 25)
        ));
        let resolution = resolve_nominal(&due.nominal);
        let following = following_due(&definition, &due.nominal, &resolution).unwrap();
        assert!(matches!(
            following.nominal,
            NominalScheduledOccurrenceKey::Recurring { local, .. }
                if local.date() == jiff::civil::date(2026, 11, 1)
        ));
    }

    #[test]
    fn monthly_projection_skips_short_months_and_keeps_local_time() {
        let definition = routine_definition(Recurrence::Monthly {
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

    #[test]
    fn daily_projection_after_dst_gap_uses_the_next_local_day() {
        let gap_zone = ValidatedZone::parse("America/Los_Angeles").unwrap();
        let zone_name = gap_zone.name().to_owned();
        let definition = routine_definition(Recurrence::Daily {
            at_local: jiff::civil::time(2, 30, 0, 0),
            zone: gap_zone,
        });
        let gap_key = NominalScheduledOccurrenceKey::Recurring {
            routine: definition.id,
            revision: definition.revision,
            local: jiff::civil::date(2024, 3, 10).at(2, 30, 0, 0),
            zone_name,
        };
        let gap_resolution = resolve_nominal(&gap_key);
        assert!(matches!(
            gap_resolution,
            OccurrenceResolution::SkippedGap { .. }
        ));
        let after_gap = following_due(&definition, &gap_key, &gap_resolution).unwrap();
        assert!(matches!(
            after_gap.nominal,
            NominalScheduledOccurrenceKey::Recurring { local, .. }
                if local.date() == jiff::civil::date(2024, 3, 11)
        ));
    }
}
