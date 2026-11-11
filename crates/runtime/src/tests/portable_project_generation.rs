use super::{create_test_seat, durable_answer, test_runtime_with};
use crate::{Runtime, RuntimeCommand, testing::ScriptedProvider};
use hull_core::{
    CommandId, ContentBlock, Message, MessageId, MissionId, ProjectId, QueueItemId, Role, RunId,
    Scope, SeatId, TaskId,
};
use std::path::Path;
use std::sync::Arc;

#[tokio::test]
async fn dynamically_added_seat_generates_when_unrelated_definition_source_is_missing() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        data.path(),
        Arc::new(ScriptedProvider::new(vec![durable_answer()])),
    );
    let project = ProjectId::new();
    let lead = SeatId::new();
    write_project_definition(project_root.path(), project, lead);
    runtime
        .import_project_folder(project_root.path().to_path_buf())
        .await
        .unwrap()
        .unwrap();

    std::fs::remove_file(project_root.path().join("missions/spec.md")).unwrap();
    let added_seat = SeatId::new();
    create_test_seat(&runtime, project, added_seat).await;
    assert!(generate_for_seat(&runtime, project, added_seat).await);

    std::fs::remove_file(project_root.path().join("roles/lead.md")).unwrap();
    assert!(!generate_for_seat(&runtime, project, lead).await);
}

fn write_project_definition(root: &Path, project: ProjectId, lead: SeatId) {
    std::fs::create_dir_all(root.join(".hull")).unwrap();
    std::fs::create_dir_all(root.join("roles")).unwrap();
    std::fs::create_dir_all(root.join("missions")).unwrap();
    std::fs::write(root.join("roles/lead.md"), "Lead instructions").unwrap();
    std::fs::write(root.join("missions/spec.md"), "Mission spec").unwrap();
    let manifest = format!(
        r#"{{"version":1,"project":{{"id":"{project}","name":"Portable project"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}],"missions":[{{"id":"{}","name":"Mission","spec":"missions/spec.md"}}]}}"#,
        MissionId::new()
    );
    std::fs::write(root.join(".hull/project.json"), manifest).unwrap();
}

async fn generate_for_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) -> bool {
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Generate for portable seat".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime
        .generate_with_seat_model_selection(
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Start work".into(),
                }],
            )],
            Some(32),
            None,
        )
        .await
        .is_ok()
}
