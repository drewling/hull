use super::*;
use hull_core::{Actor, CreateWorkInput, TaskState};
use hull_core::{
    ContentBlock, Message, MessageId, Role, RunId, RunState, RunTarget, TaskId, Timestamp,
};
use hull_store::{GenerateAdmissionOptions, NewRun, PendingMessage};
use std::sync::{Arc, Barrier};

fn framed(store: &Store, pending: &PendingMessage) -> Message {
    let (sender, label) = store
        .message_sender_label(pending.work.map(|(project, _)| project), pending.from_seat)
        .unwrap();
    Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: format!("Message from {sender}:\n\n{}", pending.text),
        }],
    )
    .with_sender_label(label)
}
#[test]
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
        user_message: None,
    };
    let work = CreateWorkInput {
        task,
        scope: Scope::of_project(project),
        title: "One message".into(),
        outcome: "do work once".into(),
        done_condition: "Done".into(),
        owner,
        // The task starts from the framed message the Store derives from the pending message.
        input: vec![framed(&store, &pending)],
    };
    store
        .insert_pending_message(&pending, Some((&work, None)))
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
        user_message: None,
    };
    store.insert_pending_message(&pending, None).unwrap();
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

#[test]
fn concurrent_final_replies_settle_a_request_once() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let requester = SeatId::new();
    let owner = SeatId::new();
    let request = TaskId::new();
    store
        .create_project(project, "Replies", directory.path())
        .unwrap();
    for (seat, name) in [(requester, "Requester"), (owner, "Owner")] {
        store.create_seat(project, seat, name, "worker").unwrap();
    }
    let request_message = PendingMessage {
        id: MessageId::new(),
        seat: owner,
        work: Some((project, request)),
        from_seat: requester,
        text: "finish this once".into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    };
    let work = CreateWorkInput {
        task: request,
        scope: Scope::of_project(project),
        title: "One reply".into(),
        outcome: "finish this once".into(),
        done_condition: "Done".into(),
        owner,
        input: vec![framed(&store, &request_message)],
    };
    store
        .insert_pending_message(&request_message, Some((&work, None)))
        .unwrap();
    let replies = ["first", "second"].map(|text| PendingMessage {
        id: MessageId::new(),
        seat: SeatId::HULL_LEAD,
        work: None,
        from_seat: owner,
        text: text.into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    });
    let barrier = Arc::new(Barrier::new(3));
    let results = std::thread::scope(|scope| {
        let handles = replies
            .iter()
            .map(|reply| {
                let store = store.clone();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    store.insert_final_reply_message(reply, None, &[request])
                })
            })
            .collect::<Vec<_>>();
        barrier.wait();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|inserted| **inserted).count(), 1);
    let pending = store.pending_messages(None).unwrap();
    assert_eq!(pending.len(), 1);
    assert!(replies.iter().any(|reply| reply.id == pending[0].id));
}

#[test]
fn waiting_hull_admits_both_final_answers_once_after_reopen() {
    let dir = TempDir::new().unwrap();
    let store = open_store(&dir);
    let project = ProjectId::new();
    store.create_project(project, "Group", dir.path()).unwrap();
    let hull = SeatId::HULL_LEAD;
    let run = NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat: hull,
        route_id: "route".into(),
        model: "model".into(),
    };
    store.begin_run(&run).unwrap();
    let assign = |run_id, name: &str| {
        let task = TaskId::new();
        let owner = SeatId::new();
        store.create_seat(project, owner, name, "worker").unwrap();
        let request = PendingMessage {
            id: MessageId::new(),
            seat: owner,
            work: Some((project, task)),
            from_seat: hull,
            text: "Answer".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let work = CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: format!("Read {name}.csv"),
            outcome: "Answer".into(),
            done_condition: "Done".into(),
            owner,
            input: vec![framed(&store, &request)],
        };
        store
            .insert_pending_message_for_run(&request, Some((&work, None)), (run_id, None))
            .unwrap();
        (
            task,
            PendingMessage {
                id: MessageId::new(),
                seat: hull,
                work: None,
                from_seat: owner,
                text: "Same".into(),
                display_text: None,
                created_at: Timestamp::now(),
                user_message: None,
            },
        )
    };
    let (a, quick) = assign(run.id, "Quick");
    let (c, stopped) = assign(run.id, "Stopped");
    store
        .group_hull_assignments(run.id, &[(a, None), (c, None)])
        .unwrap();
    store
        .finish_run(run.id, RunState::Completed, hull, None)
        .unwrap();

    // An unrelated request between yields must never block this handoff.
    let other = NewRun {
        id: RunId::new(),
        ..run.clone()
    };
    store.begin_run(&other).unwrap();
    let (unrelated, separate) = assign(other.id, "Other");
    store
        .finish_run(other.id, RunState::Completed, hull, None)
        .unwrap();

    let edit = NewRun {
        id: RunId::new(),
        ..run.clone()
    };
    store.begin_run(&edit).unwrap();
    store
        .insert_final_reply_message(&quick, None, &[a])
        .unwrap();
    assert!(store.waiting_hull_assignment(a).unwrap());
    let (b, slow) = assign(edit.id, "Slow");
    store
        .group_hull_assignments(edit.id, &[(b, Some(a))])
        .unwrap();
    store
        .begin_run(&NewRun {
            id: RunId::new(),
            target: RunTarget::Project { project, task: c },
            seat: stopped.from_seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .finish_run(edit.id, RunState::Completed, hull, None)
        .unwrap();
    assert_eq!(
        store.pending_hull_reply(&framed(&store, &quick)).unwrap(),
        None
    );
    let update = PendingMessage {
        id: MessageId::new(),
        ..quick.clone()
    };
    store.insert_pending_message(&update, None).unwrap();
    let plain = framed(&store, &update);
    assert_eq!(store.pending_hull_reply(&plain).unwrap(), Some(plain));
    drop(store);
    let store = open_store(&dir);
    assert_eq!(
        store.waiting_hull_reply(project, c).unwrap(),
        Some(quick.clone())
    );
    let sender = RunId::new();
    store
        .begin_run(&NewRun {
            id: sender,
            target: RunTarget::Project { project, task: b },
            seat: slow.from_seat,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .insert_final_reply_message_for_run(&slow, None, (sender, None), &[b])
        .unwrap();
    let combined = store
        .pending_hull_reply(&framed(&store, &slow))
        .unwrap()
        .unwrap();
    assert!(matches!(combined.content(), [ContentBlock::Text { text }]
        if text.contains(r#"Quick on Group for "Read Quick.csv""#)
            && text.contains(r#"Slow on Group for "Read Slow.csv""#)
            && text.contains(&format!("final=true from run_id {sender}"))
            && text.matches("Same").count() == 2));
    assert_eq!(
        combined.display_text(),
        Some("Group / Quick: Same\n\nGroup / Slow: Same")
    );
    let next = NewRun {
        id: RunId::new(),
        ..run
    };
    store
        .admit_generate(
            &next,
            GenerateAdmissionOptions {
                initial_user_turn: Some(&combined),
                pending_message: Some(&slow),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(store.pending_messages(None).unwrap(), vec![update]);
    assert!(!store.waiting_hull_assignment(a).unwrap());
    store
        .insert_final_reply_message(&separate, None, &[unrelated])
        .unwrap();
    let plain = framed(&store, &separate);
    assert_eq!(store.pending_hull_reply(&plain).unwrap(), Some(plain));
    assert_eq!(
        store.pending_hull_reply(&framed(&store, &quick)).unwrap(),
        None
    );
    assert_eq!(
        store.transcripts_for_run(next.id).unwrap()[0].message,
        combined
    );
}

#[test]
fn a_sender_is_named_by_its_own_project_and_pod() {
    let (directory, website) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let store = open_store(&directory);
    let (hull, site, pod) = (ProjectId::new(), ProjectId::new(), hull_core::PodId::new());
    store
        .create_project(hull, "Hull", directory.path())
        .unwrap();
    store
        .create_project(site, "Website", website.path())
        .unwrap();
    store
        .create_pod(hull_core::CreatePodInput {
            project: hull,
            pod,
            name: "Engineering".into(),
            actor: Actor::User,
        })
        .unwrap();
    let (grouped, ungrouped) = (SeatId::new(), SeatId::new());
    store
        .create_seat(hull, grouped, "Reviewer", "worker")
        .unwrap();
    store
        .create_seat(site, ungrouped, "Reviewer", "worker")
        .unwrap();
    store
        .set_seat_pod(hull_core::SetSeatPodInput {
            project: hull,
            seat: grouped,
            pod: Some(pod),
            actor: Actor::User,
        })
        .unwrap();
    // The reader's own project never changes the path.
    for reader in [None, Some(hull), Some(site)] {
        let path = |seat| store.message_sender_label(reader, seat).unwrap().1;
        assert_eq!(path(grouped), "Hull / Engineering / Reviewer");
        assert_eq!(path(ungrouped), "Website / Reviewer");
    }
}

#[test]
fn ended_work_stays_pending_only_while_something_can_continue_it() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let [asker, worker] = [SeatId::new(), SeatId::new()];
    store
        .create_project(project, "Ended work", directory.path())
        .unwrap();
    for (seat, name) in [(asker, "Asker"), (worker, "Worker")] {
        store.create_seat(project, seat, name, "worker").unwrap();
    }
    let send = |from: Option<SeatId>, to: SeatId, settles: Option<TaskId>| {
        let task = TaskId::new();
        let pending = PendingMessage {
            id: MessageId::new(),
            seat: to,
            work: Some((project, task)),
            from_seat: from.unwrap_or(to),
            text: "text".into(),
            display_text: None,
            created_at: Timestamp::now(),
            user_message: None,
        };
        let input = framed(&store, &pending);
        let work = CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Title".into(),
            outcome: "text".into(),
            done_condition: "Done".into(),
            owner: to,
            input: vec![input.clone()],
        };
        match (from, settles) {
            // The user's own message has no requester.
            (None, _) => store.create_work(work).unwrap(),
            (_, Some(request)) => assert!(
                store
                    .insert_final_reply_message(&pending, Some((&work, None)), &[request])
                    .unwrap()
            ),
            (_, None) => store
                .insert_pending_message(&pending, Some((&work, None)))
                .unwrap(),
        }
        (task, to, from.map(|_| pending), input)
    };
    let run = |(task, seat, pending, input): &(TaskId, SeatId, Option<PendingMessage>, Message),
               state| {
        let new = NewRun {
            id: RunId::new(),
            target: RunTarget::Project {
                project,
                task: *task,
            },
            seat: *seat,
            route_id: "route".into(),
            model: "model".into(),
        };
        store
            .admit_generate(
                &new,
                GenerateAdmissionOptions {
                    initial_user_turn: Some(input),
                    pending_message: pending.as_ref(),
                    ..Default::default()
                },
            )
            .unwrap();
        store.finish_run(new.id, state, *seat, None).unwrap();
    };
    let state = |task: TaskId| store.work_snapshot(project, task, 10).unwrap().state;

    for (ended, expected) in [
        (RunState::Cancelled, TaskState::Cancelled),
        (RunState::Failed, TaskState::Cancelled),
        (RunState::Completed, TaskState::Completed),
    ] {
        let request = send(Some(asker), worker, None);
        run(&request, ended);
        if ended != RunState::Cancelled {
            assert_eq!(
                state(request.0),
                TaskState::Pending,
                "{ended:?} owes an answer"
            );
        }
        if ended == RunState::Cancelled {
            assert_eq!(state(request.0), expected, "a stopped request is over");
            continue;
        }
        let reply = send(Some(worker), asker, Some(request.0));
        assert_eq!(state(request.0), expected, "{ended:?} and answered");
        assert_eq!(state(reply.0), TaskState::Pending, "the reply is unread");
        run(&reply, ended);
        assert_eq!(state(reply.0), expected, "a read reply leaves nothing");
    }
    // Nobody is owed an answer to the user's own task or one the seat sent itself.
    let mut routine_task = None;
    for from in [None, Some(worker)] {
        for ended in [RunState::Completed, RunState::Failed, RunState::Interrupted] {
            let own = send(from, worker, None);
            run(&own, ended);
            let expected = if ended == RunState::Completed {
                TaskState::Completed
            } else {
                TaskState::Cancelled
            };
            assert_eq!(state(own.0), expected, "{from:?} {ended:?} owes nobody");
            if from.is_none() && ended == RunState::Completed {
                routine_task = Some(own.0);
            }
        }
    }
    let interrupted = send(Some(asker), worker, None);
    run(&interrupted, RunState::Interrupted);
    let page = store.project_work_page(project, None, 100).unwrap();
    assert_eq!(
        page.pending_count, 1,
        "only the interrupted request is open"
    );

    // Work that ended before tasks closed with their runs is corrected by the upgrade. A routine's
    // answered question whose wake was given up on starts over first, so its work stays open.
    drop(store);
    let routine_task = routine_task.unwrap();
    let database = directory.path().join("hull.sqlite3");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(&format!(
            "PRAGMA foreign_keys=OFF; UPDATE tasks SET state='pending'; PRAGMA user_version=114;
             INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
                 VALUES('{project}','o','r',1,'k','running','c','{{\"task\":\"{routine_task}\"}}','2026-01-01T00:00:00Z');
             INSERT INTO wake_intents(id,project_id,task_id,target_seat,decision_id,state,attempts,last_failure,stop_reason)
                 VALUES('w','{project}','{routine_task}','{worker}','d','pending',3,'transient','attempts_exhausted');"
        ))
        .unwrap();
    drop(connection);
    let store = open_store(&directory);
    let mut expected = page.items.clone();
    for item in &mut expected {
        if item.task == routine_task {
            item.state = TaskState::Pending;
        }
    }
    let upgraded = store.project_work_page(project, None, 100).unwrap();
    assert_eq!(upgraded.items, expected);
    let wake = rusqlite::Connection::open(&database)
        .unwrap()
        .query_row(
            "SELECT attempts,stop_reason,last_failure FROM wake_intents WHERE id='w'",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(wake, (0, None, None));
}
