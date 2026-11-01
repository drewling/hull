use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use crate::{Runtime, RuntimeCommand, ToolRegistration};
use hull_core::{
    AttemptId, CommandId, MessageId, ProjectId, QueueItemId, RunId, Scope, SeatId, TaskId,
};

use super::{
    SkillToolProvider, create_test_seat, generate_command, test_runtime_with_tools,
    transcript_path_for_run,
};

async fn create_skill_project(
    runtime: &Runtime,
    project: ProjectId,
    name: &str,
    root: Option<PathBuf>,
    task_title: &str,
) -> (SeatId, TaskId) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: name.to_owned(),
            root,
        })
        .await
        .unwrap();
    let seat = SeatId::new();
    create_test_seat(runtime, project, seat).await;
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: task_title.to_owned(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    (seat, task)
}

async fn request_skill(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    prompt: &str,
) {
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            prompt,
            Some(64),
        ))
        .await
        .unwrap();
}

async fn assert_unavailable_skill_roots(runtime: &Runtime, root: &Path) {
    for missing_root in [None, Some(root.join("missing-project-root"))] {
        if let Some(path) = &missing_root {
            fs::create_dir(path).unwrap();
        }
        let project = ProjectId::new();
        create_skill_project(
            runtime,
            project,
            "unavailable skill root",
            missing_root.clone(),
            "no inherited project skills",
        )
        .await;
        if let Some(path) = missing_root {
            fs::remove_dir(path).unwrap();
        }
        assert!(runtime.project_skill_registration(project).await.is_none());
        assert!(runtime.skill_model_index(project).await.is_none());
    }
}

fn write_skill(root: &Path, description: &str, body: &str) {
    let skill_dir = root.join(".agents/skills/review-diff");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        format!("---\nname: review-diff\ndescription: {description}\n---\n{body}"),
    )
    .unwrap();
}

#[tokio::test]
async fn runtime_exposes_skill_metadata_then_loads_the_body_on_request() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    write_skill(
        &project_root,
        "Fallback project skill.",
        "PRIVATE_SKILL_BODY",
    );
    let other_project_root = root.path().join("other-workspace");
    write_skill(
        &other_project_root,
        "Stored project skill.",
        "STORED_PROJECT_SKILL_BODY",
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let saw_index = Arc::new(AtomicBool::new(false));
    let saw_body = Arc::new(AtomicBool::new(false));
    let loaded_bodies = Arc::new(Mutex::new(Vec::new()));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(SkillToolProvider {
            calls: calls.clone(),
            saw_metadata_only_index: saw_index.clone(),
            saw_loaded_body: saw_body.clone(),
            loaded_bodies: loaded_bodies.clone(),
        }),
        vec![ToolRegistration::skill_for_project(
            project,
            &project_root,
            None,
        )],
    );
    let (seat, task) =
        create_skill_project(&runtime, project, "skill fixture", None, "load skill").await;
    let other_project = ProjectId::new();
    let (other_seat, other_task) = create_skill_project(
        &runtime,
        other_project,
        "other skill fixture",
        Some(other_project_root),
        "load this project's skill",
    )
    .await;

    let fallback_index = runtime.skill_model_index(project).await.unwrap();
    assert!(fallback_index.contains("Fallback project skill"));
    let other_index = runtime.skill_model_index(other_project).await.unwrap();
    assert!(other_index.contains("Stored project skill"));
    assert!(!other_index.contains("Fallback project skill"));
    assert!(other_index.contains("HOME is not set"));
    assert_unavailable_skill_roots(&runtime, root.path()).await;

    let first_run = RunId::new();
    request_skill(
        &runtime,
        project,
        seat,
        task,
        first_run,
        "Use the review-diff skill",
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(saw_index.load(Ordering::SeqCst));
    assert!(saw_body.load(Ordering::SeqCst));
    let transcript_path = transcript_path_for_run(&runtime, project, first_run, root.path()).await;
    let transcript_before_refresh = fs::read(&transcript_path).unwrap();
    assert!(String::from_utf8_lossy(&transcript_before_refresh).contains("PRIVATE_SKILL_BODY"));

    write_skill(
        &project_root,
        "Review refreshed project changes.",
        "UPDATED_SKILL_BODY",
    );
    request_skill(
        &runtime,
        project,
        seat,
        task,
        RunId::new(),
        "Use the refreshed review-diff skill",
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(
        fs::read(transcript_path).unwrap(),
        transcript_before_refresh
    );

    request_skill(
        &runtime,
        other_project,
        other_seat,
        other_task,
        RunId::new(),
        "Use the review-diff skill",
    )
    .await;
    assert_eq!(calls.load(Ordering::SeqCst), 6);
    let loaded_bodies = loaded_bodies.lock().unwrap();
    assert!(loaded_bodies[0].contains("PRIVATE_SKILL_BODY"));
    assert!(loaded_bodies[1].contains("UPDATED_SKILL_BODY"));
    assert!(loaded_bodies[2].contains("STORED_PROJECT_SKILL_BODY"));
}
