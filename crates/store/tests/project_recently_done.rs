use hull_core::{
    Actor, ArtifactRef, CommandId, ContentHash, OwnerFence, ProjectId, ProjectRelativePath,
    QueueItemCloseReason, QueueItemId, Scope, SeatId, TaskId, Timestamp,
};
use hull_store::{CreateWorkInput, Store};
use std::collections::BTreeSet;
use tempfile::TempDir;

fn create_project_with_seat(store: &Store, name: &str) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, name)
        .expect("project creation succeeds");
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .expect("seat creation succeeds");
    (project, seat)
}

fn open_project_with_owner() -> (TempDir, Store, ProjectId, SeatId, OwnerFence) {
    let directory = TempDir::new().expect("temporary store directory");
    let store = Store::open(directory.path().join("hull.sqlite3")).expect("store opens");
    let (project, owner) = create_project_with_seat(&store, "Recently done");
    let expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    let fence = super::test_acquire_owner(&store, project, owner, "recently-done", expiry)
        .expect("project owner lease acquired")
        .fence;
    (directory, store, project, owner, fence)
}

fn create_work(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    title: &str,
    outcome: &str,
) -> (TaskId, QueueItemId) {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).expect("valid project scope"),
            title: title.to_owned(),
            outcome: outcome.to_owned(),
            done_condition: "Evidence is accepted".to_owned(),
            first_obligation: item,
            owner,
            source_revision: None,
        })
        .expect("work creation succeeds");
    (task, item)
}

fn create_accepted_work(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
    title: &str,
    outcome: &str,
) -> TaskId {
    let (task, item) = create_work(store, project, owner, title, outcome);
    let bytes = format!("accepted evidence for {title}");
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new(format!("evidence/{task}.txt")).expect("valid path"),
        content_hash: ContentHash::sha256(bytes.as_bytes()),
        media_type: Some("text/plain".to_owned()),
    };
    store
        .complete_work_with_evidence(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            vec![evidence.clone()],
        )
        .expect("work completes with evidence");
    store
        .accept_work(CommandId::new(), task, Actor::User, 2, vec![evidence])
        .expect("user accepts completed work");
    task
}

#[test]
fn recently_done_is_bounded_ordered_and_cursor_coherent() {
    let (_directory, store, project, owner, fence) = open_project_with_owner();
    let accepted = (0..7)
        .map(|index| {
            create_accepted_work(
                &store,
                project,
                owner,
                fence,
                &format!("Accepted task {index}"),
                &format!("Accepted outcome {index}"),
            )
        })
        .collect::<BTreeSet<_>>();

    let page = store
        .project_recently_done(project)
        .expect("Recently done page reads");
    assert_eq!(page.project, project);
    assert_eq!(page.items.len(), 5);
    assert!(page.has_more);
    let returned = page
        .items
        .iter()
        .map(|item| item.task)
        .collect::<BTreeSet<_>>();
    assert_eq!(returned.len(), 5);
    assert!(returned.is_subset(&accepted));
    assert!(page.items.iter().all(|item| {
        item.outcome_kind == hull_store::ProjectRecentlyDoneOutcomeKind::Accepted
            && item.title.starts_with("Accepted task ")
            && item.accepted_outcome.starts_with("Accepted outcome ")
            && item.accepted_revision == 3
            && item.completion.is_none()
    }));
    for adjacent in page.items.windows(2) {
        assert!(adjacent[0].accepted_at >= adjacent[1].accepted_at);
        if adjacent[0].accepted_at == adjacent[1].accepted_at {
            assert!(adjacent[0].task <= adjacent[1].task);
        }
    }
    let work = store
        .work_snapshot(
            project,
            *accepted.iter().next().expect("accepted task exists"),
            100,
        )
        .expect("accepted work snapshot reads");
    assert_eq!(page.work_cursor, work.cursor);
    assert!(
        work.completion.is_none(),
        "assignment completion and user acceptance do not invent a declared work result"
    );
}

#[test]
fn recently_done_is_project_scoped_and_excludes_unaccepted_or_cancelled_work() {
    let (_directory, store, project, owner, fence) = open_project_with_owner();
    let (other_project, other_owner) = create_project_with_seat(&store, "Other project");
    let expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5));
    let other_fence = super::test_acquire_owner(
        &store,
        other_project,
        other_owner,
        "other-recently-done",
        expiry,
    )
    .expect("other project owner lease acquired")
    .fence;
    let accepted_task = create_accepted_work(
        &store,
        project,
        owner,
        fence,
        "Accepted task",
        "Accepted outcome",
    );
    let foreign_task = create_accepted_work(
        &store,
        other_project,
        other_owner,
        other_fence,
        "Foreign accepted task",
        "Foreign accepted outcome",
    );
    let (unaccepted_task, unaccepted_item) = create_work(
        &store,
        project,
        owner,
        "Completed but not accepted",
        "Must remain outside Recently done",
    );
    store
        .close_queue_item(
            CommandId::new(),
            unaccepted_task,
            unaccepted_item,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        )
        .expect("obligation can close without accepting the task");
    let (cancelled_task, cancelled_item) = create_work(
        &store,
        project,
        owner,
        "Cancelled task",
        "Must remain outside Recently done",
    );
    store
        .close_queue_item(
            CommandId::new(),
            cancelled_task,
            cancelled_item,
            owner,
            QueueItemCloseReason::Cancelled,
            fence,
        )
        .expect("obligation can be cancelled");

    let page = store
        .project_recently_done(project)
        .expect("Recently done page reads");
    assert_eq!(page.items.len(), 1);
    assert!(!page.has_more);
    assert_eq!(page.items[0].task, accepted_task);
    assert_ne!(page.items[0].task, foreign_task);
    assert_ne!(page.items[0].task, unaccepted_task);
    assert_ne!(page.items[0].task, cancelled_task);

    let other_page = store
        .project_recently_done(other_project)
        .expect("other project page reads");
    assert_eq!(other_page.items.len(), 1);
    assert_eq!(other_page.items[0].task, foreign_task);
}

#[test]
fn recently_done_rejects_missing_projects() {
    let directory = TempDir::new().expect("temporary store directory");
    let store = Store::open(directory.path().join("hull.sqlite3")).expect("store opens");

    assert!(matches!(
        store.project_recently_done(ProjectId::new()),
        Err(hull_store::StoreError::ProjectNotFound)
    ));
}
