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
        started_at: None,
        finished_at: None,
        result: None,
    }
}

#[test]
fn dst_gap_cannot_create_work() {
    let (routine, revision) = routine_revision();
    let local = jiff::civil::date(2026, 3, 8).at(2, 30, 0, 0);
    let key = NominalScheduledOccurrenceKey::Recurring {
        routine,
        revision,
        local,
        zone_name: "America/New_York".to_owned(),
    };
    let mut gap = scheduled_occurrence(
        key,
        OccurrenceResolution::SkippedGap {
            local,
            zone_name: "America/New_York".to_owned(),
        },
        OccurrenceDisposition::Pending,
    );
    gap.task = Some(crate::TaskId::new());
    assert_eq!(gap.validate(), Err(OccurrenceError::ResolutionBlocked));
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
