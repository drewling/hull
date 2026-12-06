use super::{format_own_routines, pin_then_submit_own_routine};
use crate::ToolOutcome;
use hull_core::{
    ArtifactRef, ContentHash, MissedRunPolicy, PinnedRoutineWork, ProjectId, ProjectRelativePath,
    Recurrence, RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, Timestamp,
    ValidatedZone,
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
