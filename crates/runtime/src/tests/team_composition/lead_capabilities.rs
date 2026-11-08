use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn designated_lead_can_create_and_rename_seats_and_manage_project_pods() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let other_project = ProjectId::new();
    let other_project_seat = SeatId::new();
    let task = TaskId::new();
    let project_root = root.path().join("project-workspace");
    std::fs::create_dir_all(&project_root).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let saw_denied_result = Arc::new(AtomicBool::new(false));
    let saw_team_schema = Arc::new(AtomicBool::new(false));
    let saw_project_roster = Arc::new(AtomicBool::new(false));
    let saw_plan_data = Arc::new(AtomicBool::new(false));
    let saw_operator_prompt = Arc::new(AtomicBool::new(false));
    let observed_runtime = Arc::new(Mutex::new(None));
    let observations = Arc::new(Mutex::new(Vec::new()));
    let run = RunId::new();
    let provider = Arc::new(TeamCompositionProvider {
        calls: provider_calls.clone(),
        saw_tool_result: saw_tool_result.clone(),
        saw_denied_result,
        saw_team_schema: saw_team_schema.clone(),
        saw_project_roster: saw_project_roster.clone(),
        finish_after: 12,
        runtime: observed_runtime.clone(),
        observations: observations.clone(),
        project,
        seat,
        other_project_seat: Some(other_project_seat),
        worker_lookup: WorkerLookup::None,
        worker_create_mission: false,
        worker_create_seat: false,
        create_seat_on_invocation: Some(11),
        saw_plan_data: saw_plan_data.clone(),
        saw_operator_prompt: saw_operator_prompt.clone(),
    });
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .create_project_with_root(CommandId::new(), project, "Team composition", &project_root)
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, seat)
        .unwrap();
    store
        .create_project(CommandId::new(), other_project, "Separate roster")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            other_project,
            other_project_seat,
            "Not in this project",
            "worker",
        )
        .unwrap();
    drop(store);
    let runtime = test_runtime_with_tools(root.path(), provider.clone(), team_tools(project));
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Organize the team".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    *observed_runtime.lock().unwrap() = Some(runtime.clone());

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Rename my seat, create two pods, rename the first, move me between them, then unassign me",
            Some(64),
        ))
        .await
        .unwrap();

    let roster = assert_team_composition_outputs(
        &runtime,
        project,
        &provider_calls,
        &saw_tool_result,
        &saw_team_schema,
        &saw_project_roster,
        &saw_plan_data,
    )
    .await;

    assert_project_mission_created(&runtime, project, other_project).await;

    assert_team_snapshots_preserve_runtime_ownership(&observations, seat);
    assert!(saw_operator_prompt.load(Ordering::SeqCst));
    verify_team_composition_replay_and_reopen(
        root.path(),
        runtime,
        provider,
        observed_runtime,
        project,
        roster,
    )
    .await;
}
