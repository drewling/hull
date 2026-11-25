use super::*;

fn routine_revision() -> (RoutineId, RoutineRevision) {
    (RoutineId::new(), RoutineRevision::FIRST)
}

fn scheduled_occurrence(
    key: NominalScheduledOccurrenceKey,
    resolution: OccurrenceResolution,
    disposition: OccurrenceDisposition,
) -> Occurrence {
    let (routine, routine_revision) = match &key {
        NominalScheduledOccurrenceKey::OneOff {
            routine, revision, ..
        }
        | NominalScheduledOccurrenceKey::Recurring {
            routine, revision, ..
        } => (*routine, *revision),
    };
    Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::Scheduled(key),
        routine,
        routine_revision,
        timing: OccurrenceTiming::Scheduled { resolution },
        disposition,
        task: None,
        wake: None,
        run: None,
        created_at: Timestamp::now(),
        delivered_at: None,
        started_at: None,
        finished_at: None,
        result: None,
    }
}

#[test]
fn skipped_dst_gap_is_recordable_without_fabricated_work_links() {
    let (routine, revision) = routine_revision();
    let local = jiff::civil::date(2026, 3, 8).at(2, 30, 0, 0);
    let key = NominalScheduledOccurrenceKey::Recurring {
        routine,
        revision,
        local,
        zone_name: "America/New_York".to_owned(),
    };
    let occurrence = scheduled_occurrence(
        key.clone(),
        OccurrenceResolution::SkippedGap {
            local,
            zone_name: "America/New_York".to_owned(),
        },
        OccurrenceDisposition::Skipped {
            reason: SkipReason::DstGap,
        },
    );
    assert!(occurrence.validate().is_ok());

    let mut invalid = scheduled_occurrence(
        key,
        OccurrenceResolution::SkippedGap {
            local,
            zone_name: "America/New_York".to_owned(),
        },
        OccurrenceDisposition::Enqueued,
    );
    invalid.task = Some(crate::TaskId::new());
    assert_eq!(invalid.validate(), Err(OccurrenceError::ResolutionBlocked));
}

#[test]
fn pre_dispatch_failure_has_a_reason_without_fabricated_delivery_or_start() {
    let (routine, revision) = routine_revision();
    let created_at = Timestamp::now();
    let command = CommandId::new();
    let occurrence = Occurrence {
        id: OccurrenceId::new(),
        key: OccurrenceKey::RunNow { command },
        routine,
        routine_revision: revision,
        timing: OccurrenceTiming::RunNow {
            requested_at: created_at,
        },
        disposition: OccurrenceDisposition::Failed {
            reason: OccurrenceFailureReason::CredentialUnavailable,
        },
        task: None,
        wake: None,
        run: None,
        created_at,
        delivered_at: None,
        started_at: None,
        finished_at: Some(created_at),
        result: None,
    };
    assert!(occurrence.validate().is_ok());

    let mut unfinished = occurrence;
    unfinished.finished_at = None;
    assert_eq!(
        unfinished.validate(),
        Err(OccurrenceError::InvalidTransition)
    );
}

#[test]
fn coalesced_occurrence_must_be_covered_by_a_consistent_nominal_range() {
    let (routine, revision) = routine_revision();
    let recurring_key = |day| NominalScheduledOccurrenceKey::Recurring {
        routine,
        revision,
        local: jiff::civil::date(2026, 1, day).at(9, 0, 0, 0),
        zone_name: "America/Los_Angeles".to_owned(),
    };
    let covered = NominalRange {
        first: recurring_key(1),
        last: recurring_key(3),
    };
    assert!(covered.validate().is_ok());
    let mut occurrence = scheduled_occurrence(
        recurring_key(2),
        OccurrenceResolution::Resolved {
            scheduled_for: Timestamp::now(),
            offset_seconds: -28_800,
        },
        OccurrenceDisposition::Coalesced {
            into: OccurrenceId::new(),
            covered,
            count: 3,
        },
    );
    assert!(occurrence.validate().is_ok());

    occurrence.key = OccurrenceKey::Scheduled(recurring_key(4));
    assert_eq!(occurrence.validate(), Err(OccurrenceError::InvalidRange));

    let different_zone = NominalRange {
        first: recurring_key(1),
        last: NominalScheduledOccurrenceKey::Recurring {
            routine,
            revision,
            local: jiff::civil::date(2026, 1, 3).at(9, 0, 0, 0),
            zone_name: "America/New_York".to_owned(),
        },
    };
    assert_eq!(
        different_zone.validate(),
        Err(OccurrenceError::InvalidRange)
    );
}
