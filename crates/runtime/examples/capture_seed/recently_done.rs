use super::{
    Actor, ArtifactRef, CommandId, ContentHash, CreateWorkInput, ProjectId, ProjectRelativePath,
    QueueItemId, Runtime, RuntimeCommand, Scope, SeatId, TaskId, Timestamp, fs,
};

const ACCEPTED_WORK: &[(&str, &str)] = &[
    (
        "Project Home recently completed",
        "Add the accepted-work history to Project Home",
    ),
    (
        "Provider recovery notes",
        "Document the recovery behavior accepted by the user",
    ),
    (
        "Sidebar keyboard pass",
        "Finish the keyboard review for the project sidebar",
    ),
    (
        "Routine schedule summary",
        "Show the next scheduled run in the routine summary",
    ),
    (
        "Inbox decision labels",
        "Clarify how accepted decisions are presented in the Inbox",
    ),
    (
        "Cost coverage wording",
        "Keep partial cost coverage explicit in project summaries",
    ),
];

pub(super) async fn seed(
    runtime: &Runtime,
    artifacts: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), Box<dyn std::error::Error>> {
    for (index, (title, outcome)) in ACCEPTED_WORK.iter().enumerate() {
        seed_accepted_work(runtime, artifacts, project, seat, index, title, outcome).await?;
    }
    Ok(())
}

async fn seed_accepted_work(
    runtime: &Runtime,
    artifacts: &std::path::Path,
    project: ProjectId,
    seat: SeatId,
    index: usize,
    title: &str,
    outcome: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None)?,
                title: title.into(),
                outcome: outcome.into(),
                done_condition: "The user accepts the completed work".into(),
                first_obligation: obligation,
                owner: seat,
                source_revision: None,
            },
        })
        .await?;

    let holder = format!("capture-seed-recently-done-{index}");
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await?;
    let bytes = format!("Accepted capture evidence for {title}.").into_bytes();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/recently-done-{index}.txt"))?,
        content_hash: ContentHash::sha256(&bytes),
        media_type: Some("text/plain".into()),
    };
    let artifact_path = artifacts.join(artifact.path.as_str());
    fs::create_dir_all(
        artifact_path
            .parent()
            .ok_or("capture evidence path has no parent")?,
    )?;
    fs::write(&artifact_path, bytes)?;

    runtime
        .submit(RuntimeCommand::CompleteWorkWithEvidence {
            command_id: CommandId::new(),
            project,
            task,
            item: obligation,
            expected_work_revision: 1,
            fence: owner.fence,
            evidence: vec![artifact.clone()],
        })
        .await?;
    runtime.release_owner(project, owner.fence, holder).await?;
    runtime
        .submit(RuntimeCommand::AcceptWork {
            command_id: CommandId::new(),
            task,
            actor: Actor::User,
            expected_work_revision: 2,
            evidence: vec![artifact],
        })
        .await?;
    Ok(())
}
