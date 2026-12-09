use super::*;
use hull_core::{NominalScheduledOccurrenceKey, RoutineRevision, Timestamp};

#[test]
fn missed_ticks_keep_paused_ticks_explicit_without_recording_coalesced_ticks() {
    let routine = RoutineId::new();
    let revision = RoutineRevision::FIRST;
    let now = Timestamp::now();
    let due = |hours_ago| {
        let at = Timestamp::from_utc(now.as_utc() - jiff::SignedDuration::from_hours(hours_ago))
            .unwrap();
        DueNominal {
            due: NextDue {
                nominal: NominalScheduledOccurrenceKey::OneOff {
                    routine,
                    revision,
                    at,
                },
                resolved_at: Some(at),
            },
            resolution: OccurrenceResolution::Resolved {
                scheduled_for: at,
                offset_seconds: 0,
            },
            paused: hours_ago == 2,
        }
    };
    let missed = vec![due(4), due(3), due(2), due(1)];
    let mut history = Vec::new();

    append_catch_up_history(
        &missed,
        Timestamp::from_utc(now.as_utc() - jiff::SignedDuration::from_hours(24)),
        now,
        &mut history,
    );

    assert_eq!(history.len(), 1);
    assert!(matches!(
        &history[0].disposition,
        OccurrenceDisposition::Skipped {
            reason: SkipReason::RoutinePaused
        }
    ));
    assert_eq!(
        history[0].key,
        OccurrenceKey::Scheduled(missed[2].due.nominal.clone())
    );
}
