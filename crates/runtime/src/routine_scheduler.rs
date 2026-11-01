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
    use super::*;
    use hull_core::{ProjectId, RoutineId, RoutineRevision};

    fn recurring_key(local: jiff::civil::DateTime) -> NominalScheduledOccurrenceKey {
        NominalScheduledOccurrenceKey::Recurring {
            routine: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            local,
            zone_name: "America/New_York".to_owned(),
            tzdata_revision: IANA_TZDATA_REVISION.to_owned(),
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
        let before_gap = Timestamp::from_utc(
            chrono::DateTime::parse_from_rfc3339("2024-03-10T06:59:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        );
        let after_gap = Timestamp::from_utc(
            chrono::DateTime::parse_from_rfc3339("2024-03-10T07:31:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        );

        assert!(matches!(
            resolution,
            OccurrenceResolution::SkippedGap { .. }
        ));
        assert!(!is_due(&key, &resolution, before_gap));
        assert!(is_due(&key, &resolution, after_gap));
    }

    #[test]
    fn weekly_projection_finds_the_next_selected_civil_day() {
        let zone = ValidatedZone::parse("UTC").unwrap();
        let scheduled_at = Timestamp::from_utc(
            chrono::DateTime::parse_from_rfc3339("2026-10-24T09:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        );
        let mut definition = RoutineDefinition {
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
                },
                source_revision: hull_core::SourceRevision::new(
                    hull_core::ProjectRelativePath::new("work/source.md").unwrap(),
                    hull_core::ContentHash::sha256(b"source"),
                ),
            },
            recurrence: Recurrence::Weekly {
                weekdays: vec![jiff::civil::Weekday::Sunday],
                at_local: jiff::civil::time(8, 0, 0, 0),
                zone,
            },
            enabled: true,
            missed_policy: hull_core::MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        let due = next_due(&definition, scheduled_at).unwrap();
        assert!(
            matches!(due.nominal, NominalScheduledOccurrenceKey::Recurring { local, .. }
            if local.date() == jiff::civil::date(2026, 10, 25))
        );
        let resolution = resolve_nominal(&due.nominal);
        let following = following_due(&definition, &due.nominal, &resolution).unwrap();
        assert!(matches!(
            following.nominal,
            NominalScheduledOccurrenceKey::Recurring { local, .. }
                if local.date() == jiff::civil::date(2026, 11, 1)
        ));

        let gap_zone = ValidatedZone::parse("America/Los_Angeles").unwrap();
        definition.recurrence = Recurrence::Daily {
            at_local: jiff::civil::time(2, 30, 0, 0),
            zone: gap_zone.clone(),
        };
        let gap_key = NominalScheduledOccurrenceKey::Recurring {
            routine: definition.id,
            revision: definition.revision,
            local: jiff::civil::date(2024, 3, 10).at(2, 30, 0, 0),
            zone_name: gap_zone.name().to_owned(),
            tzdata_revision: gap_zone.tzdata_revision().to_owned(),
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
