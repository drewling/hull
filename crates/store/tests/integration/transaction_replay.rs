mod decisions;
mod project_chat;
mod task_result;

use super::{open_store, seat, team};
use hull_core::{Message, Role, TaskId};
use hull_store::CreateTaskWithInput;

#[test]
fn task_input_creation_persists_the_exact_messages_and_never_replaces_them() {
    let (directory, store, project, owner) = team();
    let request = |task, text: &str| CreateTaskWithInput {
        project,
        task,
        title: "First line".into(),
        owner,
        input: vec![Message::from_text(Role::User, text)],
    };
    let (task, existing) = (TaskId::new(), TaskId::new());
    let first = request(task, "exact authored prompt");
    let input = first.input.clone();
    store.create_task_with_input(first).unwrap();
    assert!(
        store
            .create_task_with_input(request(task, "different prompt"))
            .is_err()
    );
    store
        .create_task(project, existing, "Existing task", owner)
        .unwrap();
    assert!(
        store
            .create_task_with_input(request(existing, "exact authored prompt"))
            .is_err()
    );
    assert_eq!(store.task_input(project, existing).unwrap(), None);
    assert_eq!(
        store.task_input(project, task).unwrap(),
        Some(input.clone())
    );

    drop(store);
    let reopened = open_store(&directory);
    assert_eq!(reopened.task_input(project, task).unwrap(), Some(input));
}
