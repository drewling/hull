use super::{
    CreateRoutineArguments, created_without_readback, format_own_routines, persisted_confirmation,
    pin_then_submit_own_routine, recurrence,
};
use crate::{ContentBlock, ToolOutcome};
use hull_core::{
    ArtifactRef, ContentHash, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
    PinnedRoutineWork, ProjectId, ProjectRelativePath, Recurrence, RoutineDefinition, RoutineId,
    RoutineRevision, Scope, SeatId, Timestamp, ValidatedZone,
};
use hull_core::{RoutineListItem, RoutineListPage};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn stop_during_own_routine_input_pinning_prevents_submission() {
    let authored = ArtifactRef {
        path: ProjectRelativePath::new(".hull/work-inputs/pinned.json").unwrap(),
        content_hash: ContentHash::sha256(b"pinned instruction"),
        media_type: Some("application/json".into()),
        integrity_commitment: None,
    };
    let cancellation = CancellationToken::new();
    let (pin_started_tx, pin_started_rx) = oneshot::channel();
    let (resume_pin_tx, resume_pin_rx) = oneshot::channel();
    let pin = async move {
        let _test_result = pin_started_tx.send(());
        resume_pin_rx.await.unwrap();
        Ok(authored)
    };
    let submissions = Arc::new(AtomicUsize::new(0));
    let submit_count = Arc::clone(&submissions);
    let submit = move |_| {
        submit_count.fetch_add(1, Ordering::SeqCst);
        std::future::ready(ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "submission reached".into(),
        })
    };
    let mut outcome = Box::pin(pin_then_submit_own_routine(&cancellation, pin, submit));

    tokio::select! {
        started = pin_started_rx => assert!(started.is_ok()),
        _ = &mut outcome => panic!("routine submission should remain behind input pinning"),
    }
    cancellation.cancel();
    resume_pin_tx.send(()).unwrap();

    let outcome = outcome.await;
    assert!(matches!(outcome, ToolOutcome::Cancelled));
    assert_eq!(submissions.load(Ordering::SeqCst), 0);
}

#[test]
fn weekly_recurrence_requires_distinct_weekdays() {
    let mut arguments = CreateRoutineArguments {
        title: "Review reports".into(),
        instruction: "Review the latest reports".into(),
        target: hull_core::SeatId::new(),
        schedule_kind: "weekly".into(),
        at: None,
        time: Some("09:30".into()),
        timezone: Some("America/Chicago".into()),
        weekdays: Some(Vec::new()),
        day_of_month: None,
    };
    assert!(recurrence(&arguments).is_none());

    arguments.weekdays = Some(vec![1, 1]);
    assert!(recurrence(&arguments).is_none());

    arguments.weekdays = Some(vec![1, 5]);
    assert!(recurrence(&arguments).is_some());
}

#[test]
fn own_routine_listing_excludes_other_seats_and_deleted_records() {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let other_seat = SeatId::new();
    let mut own = routine_definition(project, seat);
    own.work.outcome = "My daily review".into();
    let mut other = routine_definition(project, other_seat);
    other.work.outcome = "Another seat's routine".into();
    let mut deleted = routine_definition(project, seat);
    deleted.work.outcome = "Deleted routine".into();
    let page = RoutineListPage {
        routines: vec![
            RoutineListItem {
                definition: own,
                deleted_at: None,
                last_run: None,
            },
            RoutineListItem {
                definition: other,
                deleted_at: None,
                last_run: None,
            },
            RoutineListItem {
                definition: deleted,
                deleted_at: Some(Timestamp::now()),
                last_run: None,
            },
        ],
        next_offset: Some(25),
    };

    let listing = format_own_routines(page, seat);

    assert!(listing.contains("My daily review"));
    assert!(!listing.contains("Another seat's routine"));
    assert!(!listing.contains("Deleted routine"));
    assert!(listing.contains("Continue with offset 25"));
}

#[test]
fn persisted_confirmation_reports_saved_schedule_and_next_run() {
    let project = ProjectId::new();
    let target = SeatId::new();
    let mut definition = routine_definition(project, target);
    let zone = ValidatedZone::parse("America/Chicago").unwrap();
    let local: jiff::civil::DateTime = "2026-11-06T09:30:00".parse().unwrap();
    let resolved_at = Timestamp::from_utc("2026-11-06T15:30:00Z".parse().unwrap()).unwrap();
    let due = hull_core::NextDue {
        nominal: NominalScheduledOccurrenceKey::Recurring {
            routine: definition.id,
            revision: definition.revision,
            local,
            zone_name: zone.name().to_owned(),
        },
        resolved_at: Some(resolved_at),
    };
    definition.recurrence = Recurrence::Weekly {
        weekdays: vec![jiff::civil::Weekday::Monday, jiff::civil::Weekday::Friday],
        at_local: "09:30".parse().unwrap(),
        zone,
    };
    definition.next_due = Some(due.clone());
    let confirmation = persisted_confirmation(project, &definition);

    assert!(confirmation.contains(&format!("Persisted target seat ID: {target}.")));
    assert!(confirmation.contains("weekly on Monday, Friday at 09:30:00 in America/Chicago"));
    assert!(confirmation.contains("2026-11-06T09:30:00 in America/Chicago"));
    assert!(confirmation.contains(&format!("{} UTC)", resolved_at.as_utc())));

    let mut unresolved_definition = definition.clone();
    let unresolved_due = NextDue {
        nominal: definition.next_due.as_ref().unwrap().nominal.clone(),
        resolved_at: None,
    };
    unresolved_definition.next_due = Some(unresolved_due.clone());
    let unresolved = persisted_confirmation(project, &unresolved_definition);
    assert!(unresolved.contains("unresolved local time 2026-11-06T09:30:00 in America/Chicago"));
    assert!(!unresolved.contains(" UTC)"));

    let mut missing_due_definition = definition.clone();
    missing_due_definition.next_due = None;
    let unavailable = persisted_confirmation(project, &missing_due_definition);
    assert!(unavailable.contains("Persisted next run: unavailable"));
    assert!(unavailable.contains("Do not create another routine"));

    let mut disabled_definition = definition.clone();
    disabled_definition.enabled = false;
    assert!(
        persisted_confirmation(project, &disabled_definition)
            .contains("Persisted next run: unavailable")
    );

    let ToolOutcome::Success { content } = created_without_readback(definition.id, project) else {
        panic!("a confirmed create must remain a success when readback fails");
    };
    assert!(matches!(
        content.as_slice(),
        [ContentBlock::Text { text }] if text.contains("Do not create another routine")
    ));
}

fn routine_definition(project: ProjectId, target: SeatId) -> RoutineDefinition {
    let path = ProjectRelativePath::new("project/routine.json").unwrap();
    RoutineDefinition {
        id: RoutineId::new(),
        revision: RoutineRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        target,
        work: PinnedRoutineWork {
            outcome: "Review support tickets".into(),
            done_condition: "The requested review is complete".into(),
            payload: ArtifactRef {
                path,
                content_hash: ContentHash::sha256(b"routine payload"),
                media_type: Some("application/json".into()),
                integrity_commitment: None,
            },
        },
        recurrence: Recurrence::Daily {
            at_local: "09:30".parse().unwrap(),
            zone: ValidatedZone::parse("America/Chicago").unwrap(),
        },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: None,
    }
}
