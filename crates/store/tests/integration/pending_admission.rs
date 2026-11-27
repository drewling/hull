use super::*;
use hull_core::CreateWorkInput;
use hull_core::{
    ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget, TaskId, Timestamp,
};
use hull_store::{GenerateAdmissionOptions, NewRun, PendingMessage};
use std::sync::{Arc, Barrier};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The active route, override and transactional rollback are one admission journey."
)]
fn pending_model_is_applied_only_by_a_successful_matching_admission() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let seat = SeatId::HULL_LEAD;
    let current = hull_core::SeatModelRoute::new("current").unwrap();
    let next = hull_core::SeatModelRoute::new("next").unwrap();
    let selected = store
        .request_seat_model_change(None, seat, 0, current.clone())
        .unwrap();
    let first = NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat,
        route_id: current.route_id.clone(),
        model: "model".into(),
    };
    store.begin_run(&first).unwrap();
    let pending = store
        .request_seat_model_change(None, seat, selected.revision, next.clone())
        .unwrap();
    assert_eq!(pending.current, Some(current.clone()));
    assert_eq!(pending.pending, Some(next.clone()));
    assert_eq!(
        store.run_record(None, first.id).unwrap().unwrap().route_id,
        current.route_id
    );
    store
        .finish_run(first.id, RunState::Completed, seat, None)
        .unwrap();
    let failed = store
        .fail_pending_seat_model_change(None, seat, pending.revision)
        .unwrap()
        .unwrap();
    let rejected = NewRun {
        id: RunId::new(),
        route_id: next.route_id.clone(),
        ..first.clone()
    };
    let failed_selection = hull_store::SeatModelAdmission {
        expected_revision: failed.revision,
        route: next.clone(),
        apply_pending: true,
    };
    assert!(matches!(
        store.admit_generate(
            &rejected,
            GenerateAdmissionOptions {
                selection: Some(&failed_selection),
                ..Default::default()
            }
        ),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(store.run_record(None, rejected.id).unwrap().is_none());
    assert_eq!(store.seat_model_selection(None, seat).unwrap(), failed);
    let pending = failed;
    let override_route = hull_core::SeatModelRoute::new("override").unwrap();
    let override_run = NewRun {
        id: RunId::new(),
        route_id: override_route.route_id.clone(),
        ..first.clone()
    };
    let override_selection = hull_store::SeatModelAdmission {
        expected_revision: pending.revision,
        route: override_route,
        apply_pending: false,
    };
    let stale_override = hull_store::SeatModelAdmission {
        expected_revision: pending.revision - 1,
        ..override_selection.clone()
    };
    assert!(matches!(
        store.admit_generate(
            &override_run,
            GenerateAdmissionOptions {
                selection: Some(&stale_override),
                ..Default::default()
            }
        ),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    store
        .admit_generate(
            &override_run,
            GenerateAdmissionOptions {
                selection: Some(&override_selection),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(store.seat_model_selection(None, seat).unwrap(), pending);
    let pending = store
        .request_seat_model_change(None, seat, pending.revision, next.clone())
        .unwrap();
    store
        .finish_run(override_run.id, RunState::Completed, seat, None)
        .unwrap();
    let apply = hull_store::SeatModelAdmission {
        expected_revision: pending.revision,
        route: next.clone(),
        apply_pending: true,
    };
    let collision = NewRun {
        route_id: next.route_id.clone(),
        ..first.clone()
    };
    let mismatched_route = hull_core::SeatModelRoute::new("mismatched").unwrap();
    let mismatched_run = NewRun {
        id: RunId::new(),
        route_id: mismatched_route.route_id.clone(),
        ..first.clone()
    };
    let mismatched = hull_store::SeatModelAdmission {
        route: mismatched_route,
        ..apply.clone()
    };
    assert!(matches!(
        store.admit_generate(
            &mismatched_run,
            GenerateAdmissionOptions {
                selection: Some(&mismatched),
                ..Default::default()
            }
        ),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(store.run_record(None, mismatched_run.id).unwrap().is_none());
    assert_eq!(store.seat_model_selection(None, seat).unwrap(), pending);
    assert!(matches!(
        store.admit_generate(
            &collision,
            GenerateAdmissionOptions {
                selection: Some(&apply),
                ..Default::default()
            }
        ),
        Err(hull_store::StoreError::Run(
            hull_store::RunErrorKind::InvalidTransition
        ))
    ));
    assert_eq!(store.seat_model_selection(None, seat).unwrap(), pending);
    let valid = NewRun {
        id: RunId::new(),
        ..collision
    };
    store
        .admit_generate(
            &valid,
            GenerateAdmissionOptions {
                selection: Some(&apply),
                ..Default::default()
            },
        )
        .unwrap();
    let applied = store.seat_model_selection(None, seat).unwrap();
    assert_eq!(applied.current, Some(next));
    assert_eq!(applied.pending, None);
    assert_eq!(applied.revision, pending.revision + 1);
}

#[test]
fn failed_pending_route_does_not_block_pinning_an_unselected_seat() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let seat = SeatId::HULL_LEAD;
    let override_route = hull_core::SeatModelRoute::new("override").unwrap();
    let pending_route = hull_core::SeatModelRoute::new("pending").unwrap();
    let default_route = hull_core::SeatModelRoute::new("default").unwrap();
    let active = NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat,
        route_id: override_route.route_id,
        model: "model".into(),
    };
    store.begin_run(&active).unwrap();
    let pending = store
        .request_seat_model_change(None, seat, 0, pending_route.clone())
        .unwrap();
    store
        .finish_run(active.id, RunState::Completed, seat, None)
        .unwrap();
    let failed = store
        .fail_pending_seat_model_change(None, seat, pending.revision)
        .unwrap()
        .unwrap();
    let next = NewRun {
        id: RunId::new(),
        route_id: default_route.route_id.clone(),
        ..active
    };
    let selection = hull_store::SeatModelAdmission {
        expected_revision: failed.revision,
        route: default_route.clone(),
        apply_pending: true,
    };
    store
        .admit_generate(
            &next,
            GenerateAdmissionOptions {
                selection: Some(&selection),
                ..Default::default()
            },
        )
        .unwrap();
    let saved = store.seat_model_selection(None, seat).unwrap();
    assert_eq!(saved.current, Some(default_route));
    assert_eq!(saved.pending, Some(pending_route));
    assert!(saved.pending_failed);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "Keep mismatched admission, duplicate racing, and restart guarantees in one transaction journey."
)]
fn pending_message_is_consumed_with_run_admission_and_cannot_be_replayed_after_restart() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let sender = SeatId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(project, "Pending", directory.path())
        .unwrap();
    for (seat, name) in [(sender, "Sender"), (owner, "Recipient")] {
        store.create_seat(project, seat, name, "worker").unwrap();
    }
    let pending = PendingMessage {
        id: MessageId::new(),
        seat: owner,
        work: Some((project, task)),
        from_seat: sender,
        text: "do work once".into(),
        display_text: None,
        created_at: Timestamp::now(),
    };
    let work = CreateWorkInput {
        task,
        scope: Scope::of_project(project),
        title: "One message".into(),
        outcome: "do work once".into(),
        done_condition: "Done".into(),
        owner,
    };
    store
        .insert_pending_message(&pending, Some(&work), None)
        .unwrap();
    let initial = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Sender (a teammate on this project):\n\ndo work once".into(),
        }],
    );
    let make_run = || NewRun {
        id: RunId::new(),
        target: RunTarget::Project { project, task },
        seat: owner,
        route_id: "route".into(),
        model: "model".into(),
    };

    let missing_turn = make_run();
    assert!(
        store
            .admit_generate(
                &missing_turn,
                GenerateAdmissionOptions {
                    pending_message: Some(&pending),
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert!(
        store
            .run_record(Some(project), missing_turn.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![pending.clone()]
    );

    let wrong_owner = NewRun {
        seat: sender,
        ..make_run()
    };
    assert!(matches!(
        store.admit_generate(
            &wrong_owner,
            GenerateAdmissionOptions {
                initial_user_turn: Some(&initial),
                pending_message: Some(&pending),
                ..Default::default()
            },
        ),
        Err(hull_store::StoreError::Run(
            hull_store::RunErrorKind::InvalidTransition
        ))
    ));
    assert!(
        store
            .run_record(Some(project), wrong_owner.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![pending.clone()]
    );

    let stale_run = make_run();
    let route = hull_core::SeatModelRoute::new("route").unwrap();
    let stale_selection = hull_store::SeatModelAdmission {
        expected_revision: 1,
        route,
        apply_pending: false,
    };
    assert!(matches!(
        store.admit_generate(
            &stale_run,
            GenerateAdmissionOptions {
                selection: Some(&stale_selection),
                initial_user_turn: Some(&initial),
                pending_message: Some(&pending),
                ..Default::default()
            },
        ),
        Err(hull_store::StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert!(
        store
            .run_record(Some(project), stale_run.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![pending.clone()]
    );

    for wrong_turn in [
        initial.clone().with_sender_label("Impostor".into()),
        Message::new(MessageId::new(), Role::User, vec![]),
        Message::new(pending.id, Role::Assistant, vec![]),
        Message::new(
            pending.id,
            Role::User,
            vec![
                ContentBlock::Text {
                    text: "Message from Sender (a teammate on this project):\n\ndo work once"
                        .into(),
                },
                ContentBlock::Text {
                    text: "extra".into(),
                },
            ],
        ),
    ] {
        let rejected = make_run();
        assert!(
            store
                .admit_generate(
                    &rejected,
                    GenerateAdmissionOptions {
                        initial_user_turn: Some(&wrong_turn),
                        pending_message: Some(&pending),
                        ..Default::default()
                    }
                )
                .is_err()
        );
        assert!(
            store
                .run_record(Some(project), rejected.id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.pending_messages(Some(project)).unwrap(),
            vec![pending.clone()]
        );
    }

    for wrong_text in [
        "Message from Sender (a teammate on this project):\n\nchanged text",
        "Message from Impostor (a teammate on this project):\n\ndo work once",
    ] {
        let wrong_turn = Message::new(
            pending.id,
            Role::User,
            vec![ContentBlock::Text {
                text: wrong_text.into(),
            }],
        );
        let rejected = make_run();
        assert!(
            store
                .admit_generate(
                    &rejected,
                    GenerateAdmissionOptions {
                        initial_user_turn: Some(&wrong_turn),
                        pending_message: Some(&pending),
                        ..Default::default()
                    }
                )
                .is_err()
        );
        assert_eq!(
            store.pending_messages(Some(project)).unwrap(),
            vec![pending.clone()]
        );
        assert!(
            store
                .run_record(Some(project), rejected.id)
                .unwrap()
                .is_none()
        );
    }

    store
        .rename_seat(hull_core::RenameSeatInput {
            project,
            seat: sender,
            name: "Renamed sender".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    let stale_label = make_run();
    assert!(
        store
            .admit_generate(
                &stale_label,
                GenerateAdmissionOptions {
                    initial_user_turn: Some(&initial),
                    pending_message: Some(&pending),
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert!(
        store
            .run_record(Some(project), stale_label.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![pending.clone()]
    );
    store
        .rename_seat(hull_core::RenameSeatInput {
            project,
            seat: sender,
            name: "Sender".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();

    let mut altered = pending.clone();
    altered.text = "different message".into();
    let rejected = make_run();
    assert!(
        store
            .admit_generate(
                &rejected,
                GenerateAdmissionOptions {
                    initial_user_turn: Some(&initial),
                    pending_message: Some(&altered),
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![pending.clone()]
    );
    assert!(
        store
            .run_record(Some(project), rejected.id)
            .unwrap()
            .is_none()
    );

    // Fail after the transaction has deleted the pending row: the duplicate run id forces
    // admission to roll back, including that deletion.
    let occupied = RunId::new();
    store
        .begin_run(&NewRun {
            id: occupied,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let conflicting_run = NewRun {
        id: occupied,
        ..make_run()
    };
    assert!(
        store
            .admit_generate(
                &conflicting_run,
                GenerateAdmissionOptions {
                    initial_user_turn: Some(&initial),
                    pending_message: Some(&pending),
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert_eq!(
        store.pending_messages(Some(project)).unwrap(),
        vec![pending.clone()]
    );
    assert!(store.run_record(Some(project), occupied).unwrap().is_none());

    let barrier = Arc::new(Barrier::new(3));
    let attempts = [make_run(), make_run()];
    let results = std::thread::scope(|scope| {
        let handles: Vec<_> = attempts
            .iter()
            .map(|run| {
                let barrier = barrier.clone();
                let store = store.clone();
                let pending = &pending;
                let initial = &initial;
                scope.spawn(move || {
                    barrier.wait();
                    store.admit_generate(
                        run,
                        GenerateAdmissionOptions {
                            initial_user_turn: Some(initial),
                            pending_message: Some(pending),
                            ..Default::default()
                        },
                    )
                })
            })
            .collect();
        barrier.wait();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(store.pending_messages(Some(project)).unwrap().is_empty());
    let admitted = attempts
        .iter()
        .zip(&results)
        .find_map(|(run, result)| result.is_ok().then_some(run.id))
        .unwrap();
    let rejected = attempts
        .iter()
        .zip(&results)
        .find_map(|(run, result)| result.is_err().then_some(run.id))
        .unwrap();
    assert!(store.run_record(Some(project), rejected).unwrap().is_none());
    assert_eq!(
        store.transcripts_for_run(admitted).unwrap()[0].message,
        initial
    );
    drop(store);

    let reopened = open_store(&directory);
    assert!(reopened.pending_messages(Some(project)).unwrap().is_empty());
    assert_eq!(
        reopened
            .run_record(Some(project), admitted)
            .unwrap()
            .unwrap()
            .state,
        RunState::Interrupted
    );
    assert_eq!(
        reopened
            .transcripts_for_run(admitted)
            .unwrap()
            .iter()
            .filter(|record| record.message == initial)
            .count(),
        1
    );
    let replay = make_run();
    assert!(
        reopened
            .admit_generate(
                &replay,
                GenerateAdmissionOptions {
                    initial_user_turn: Some(&initial),
                    pending_message: Some(&pending),
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert!(
        reopened
            .run_record(Some(project), replay.id)
            .unwrap()
            .is_none()
    );
}

fn assert_forged_display_is_not_admitted(
    store: &Store,
    pending: &PendingMessage,
    run: &NewRun,
    initial: &Message,
) {
    let mut forged = pending.clone();
    forged.display_text = Some("forged summary".into());
    let forged_initial = initial.clone().with_display_text("forged summary".into());
    assert!(
        store
            .admit_generate(
                run,
                GenerateAdmissionOptions {
                    initial_user_turn: Some(&forged_initial),
                    pending_message: Some(&forged),
                    ..Default::default()
                }
            )
            .is_err()
    );
    assert_eq!(store.pending_messages(None).unwrap(), vec![pending.clone()]);
    assert!(store.run_record(None, run.id).unwrap().is_none());
}

#[test]
fn host_pending_message_is_consumed_only_by_its_host_run() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let sender = SeatId::new();
    store
        .create_project(project, "Source", directory.path())
        .unwrap();
    store
        .create_seat(project, sender, "Sender", "worker")
        .unwrap();
    let pending = PendingMessage {
        id: MessageId::new(),
        seat: SeatId::HULL_LEAD,
        work: None,
        from_seat: sender,
        text: "host reply".into(),
        display_text: Some("Away: reviewing a question from Sender in Source.".into()),
        created_at: Timestamp::now(),
    };
    store.insert_pending_message(&pending, None, None).unwrap();
    drop(store);
    let store = open_store(&directory);
    assert_eq!(store.pending_messages(None).unwrap(), vec![pending.clone()]);
    let initial = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: "Message from Sender on Source:\n\nhost reply".into(),
        }],
    )
    .with_display_text(pending.display_text.clone().unwrap());
    let run = NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat: SeatId::HULL_LEAD,
        route_id: "route".into(),
        model: "model".into(),
    };
    assert_forged_display_is_not_admitted(&store, &pending, &run, &initial);
    store
        .admit_generate(
            &run,
            GenerateAdmissionOptions {
                initial_user_turn: Some(&initial),
                pending_message: Some(&pending),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store.pending_messages(None).unwrap().is_empty());
    assert_eq!(
        store.transcripts_for_run(run.id).unwrap()[0].message,
        initial
    );
}
