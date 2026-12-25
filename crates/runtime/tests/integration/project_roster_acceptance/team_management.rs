use super::*;
use hull_core::SeatModelRoute;

fn tool_errors(request: &hull_runtime::testing::RecordedRequest) -> Vec<Option<String>> {
    request
        .messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(match result.outcome() {
                hull_core::ToolOutcome::Error { code, .. } => Some(code.clone()),
                _ => None,
            }),
            _ => None,
        })
        .collect()
}

/// A project with a designated lead and Scout and an offline worker, on three routes: `strong` runs the
/// `big` model at high effort and two sources offer `small` at low effort.
async fn team_fixture(
    root: &TempDir,
    provider: Arc<ScriptedProvider>,
    (project, lead, scout): (ProjectId, SeatId, SeatId),
) -> Runtime {
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    store
        .create_project(project, "Team", &root.path().canonicalize().unwrap())
        .unwrap();
    store.ensure_project_lead(project, lead, None).unwrap();
    store
        .create_seat(project, scout, "Scout", "worker")
        .unwrap();
    let offline = SeatId::new();
    store
        .create_seat(project, offline, "Offline", "worker")
        .unwrap();
    store
        .set_seat_model(project, offline, SeatModelRoute::new("removed").unwrap())
        .unwrap();
    drop(store);
    let provider_id = ProviderId::from("primary");
    let routes = [
        ("strong", "big"),
        ("cheap", "small"),
        ("alternate", "small"),
    ];
    let runtime = Runtime::open_with_tools(
        root.path(),
        routes
            .iter()
            .map(|(id, model)| {
                Route::new(
                    RouteId::from(*id),
                    provider_id.clone(),
                    "https://example.invalid",
                    *model,
                    None,
                )
            })
            .collect(),
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_set_working_directory(project)],
        Some(
            hull_runtime::capture_login_shell_environment(
                std::path::Path::new("/bin/sh"),
                vec![("HOME".into(), root.path().as_os_str().to_owned())],
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap(),
        ),
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(RouteId::from("cheap")),
            configured_routes: routes.iter().map(|(id, _)| RouteId::from(*id)).collect(),
            route_summaries: routes
                .iter()
                .map(|(id, model)| hull_runtime::ConfiguredRouteSummary {
                    id: RouteId::from(*id),
                    provider_id: "primary".into(),
                    credential_route: None,
                    model: (*model).into(),
                    enabled: true,
                    provider_name: "OpenAI",
                    oauth_provider: None,
                    allows_keyless: false,
                    has_credential_metadata: true,
                    supports_effort: true,
                })
                .collect(),
            request_defaults: [("strong", "high"), ("cheap", "low"), ("alternate", "low")]
                .iter()
                .map(|(id, effort)| {
                    (
                        RouteId::from(*id),
                        hull_runtime::ProviderRequestDefaults {
                            effort: Some((*effort).into()),
                            max_output_tokens: None,
                        },
                    )
                })
                .collect(),
            provider_config_unavailable: false,
        })
        .unwrap();
    runtime.pin_project_roots().await.unwrap();
    runtime
}

#[tokio::test]
async fn seats_get_unique_names_and_only_idle_teammates_can_be_removed() {
    let root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "dupe",
                "project.create_seat",
                serde_json::json!({"name":" scout ","model":"big","instructions":"Scout again"}),
            ),
            (
                "remove-lead",
                "project.remove_seat",
                serde_json::json!({"seat":lead}),
            ),
            (
                "remove-self",
                "project.remove_seat",
                serde_json::json!({"seat":scout}),
            ),
            (
                "rename-as-worker",
                "project.rename",
                serde_json::json!({"name":"Mine"}),
            ),
        ]),
        text_turn("asked"),
        tool_calls_turn(&[
            (
                "remove",
                "project.remove_seat",
                serde_json::json!({"seat":scout}),
            ),
            (
                "rename",
                "project.rename",
                serde_json::json!({"name":" Testbed "}),
            ),
        ]),
        text_turn("done"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;

    run_team_request(&runtime, project, scout, &RouteId::from("cheap")).await;
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;

    provider.requests(|requests| {
        let removal = Some("lead_seat_removal".to_owned());
        assert_eq!(
            tool_errors(&requests[1]),
            vec![
                Some("seat_name_taken".to_owned()),
                removal.clone(),
                removal,
                Some("not_authorized".to_owned())
            ]
        );
        assert_eq!(tool_errors(&requests[3]), vec![None, None]);
    });
    let roster = runtime.project_roster(project, 500).await.unwrap();
    let names: Vec<_> = roster.seats.iter().map(|seat| seat.name.as_str()).collect();
    assert_eq!(names, ["Lead", "Offline"]);
    let page = runtime.list_projects(0, 10).await.unwrap();
    assert_eq!(
        page.projects[0].name, "Testbed",
        "only the lead's rename applies"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn removing_a_seat_withdraws_only_the_questions_that_were_about_it() {
    let root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "about",
            "project.ask_user",
            serde_json::json!({"question":"Keep Scout?","about_seat":scout}),
        ),
        tool_turn(
            "unrelated",
            "project.ask_user",
            serde_json::json!({"question":"Which logs?"}),
        ),
        tool_turn(
            "remove",
            "project.remove_seat",
            serde_json::json!({"seat":scout}),
        ),
        text_turn("done"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    for _ in 0..3 {
        run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    }

    provider.requests(|requests| assert_eq!(tool_errors(&requests[3]), vec![None; 3]));
    let context = hull_runtime::DecisionReadContext::for_local_user_including_host(vec![project]);
    let waiting = runtime
        .decision_inbox_page(
            &context,
            hull_runtime::DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .await
        .unwrap();
    let questions: Vec<_> = waiting
        .decisions
        .iter()
        .map(|decision| decision.request.question.as_str())
        .collect();
    assert_eq!(questions, ["Which logs?"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// Staffing names every seat, the lead included, that has no standing instructions (including a
/// legacy whitespace-only prompt), and never one that has its own.
#[tokio::test]
async fn staffing_flags_existing_seats_without_standing_instructions() {
    let root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let create = |name: &str| {
        tool_calls_turn(&[
            (
                "create",
                "project.create_seat",
                serde_json::json!({"name":name,"model":"big","instructions":"First task","role_prompt":"Review code"}),
            ),
            (
                "list",
                "project.list_seats",
                serde_json::json!({"project_id":project}),
            ),
        ])
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        create("Reviewer"),
        with_usage(text_turn("done"), 1_200, 5),
        create("Editor"),
        with_usage(text_turn("done"), 1_300, 5),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    let save = async |seat, text: &str| {
        runtime
            .set_seat_role_prompt(project, seat, Some(text.into()))
            .await
            .unwrap();
    };
    runtime
        .request_seat_model_change(project, lead, SeatModelRoute::new("cheap").unwrap())
        .await
        .unwrap();
    save(scout, "Keep this").await;
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    save(lead, "Lead well").await;
    // The current write path rejects blank prompts, but existing databases can contain values
    // written before that validation. Treat all Rust whitespace as absent standing instructions.
    rusqlite::Connection::open(root.path().join("hull.sqlite"))
        .unwrap()
        .execute(
            "UPDATE seats SET role_prompt=?1 WHERE project_id=?2 AND id=?3",
            rusqlite::params!["\t\n\u{2003}", project.to_string(), scout.to_string()],
        )
        .unwrap();
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    provider.requests(|requests| {
        for (request, first, lead_has_one, scout_is_listed) in
            [(1, "Lead", false, false), (3, "Scout", true, true)]
        {
            let results = format!("{:?}", requests[request].messages).replace('\\', "");
            let (_, notice) = results.rsplit_once("no role_prompt: ").unwrap();
            let (seats, _) = notice.split_once(". Give").unwrap();
            assert!(seats.starts_with(first), "{seats}");
            assert_eq!(seats.contains("Scout"), scout_is_listed, "{seats}");
            assert!(!seats.contains("Reviewer"), "{seats}");
            let (_, row) = results.rsplit_once(&format!(r#"{{"id":"{lead}""#)).unwrap();
            let (row, _) = row.split_once('}').unwrap();
            let flag = format!(r#""has_role_prompt":{lead_has_one}"#);
            assert!(row.contains(&flag), "{flag}: {row}");
            // By its second turn the lead has reported its context; a seat just added has
            // neither.
            assert_eq!(
                row.contains(r#""context_tokens":1200"#),
                request == 3,
                "{row}"
            );
            assert!(row.contains(r#""last_worked":"#), "{row}");
            let (_, added) = results.rsplit_once(r#""name":"Reviewer""#).unwrap();
            let (added, _) = added.split_once('}').unwrap();
            assert!(
                !added.contains("context_tokens") && !added.contains("last_worked"),
                "{added}"
            );
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A seat's fresh start waits for the reply it needs, then drops the earlier chat for its next
/// task once, keeps its standing instructions and leaves the history and the reason on show.
#[tokio::test]
async fn a_fresh_start_waits_for_open_work_then_applies_once() {
    let root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let fresh = |seat: Option<SeatId>, reason: &'static str| {
        (
            reason,
            "project.start_seat_fresh",
            seat.map_or_else(
                || serde_json::json!({"reason":reason}),
                |seat| serde_json::json!({"seat":seat,"reason":reason}),
            ),
        )
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            fresh(Some(lead), "Not mine to ask"),
            fresh(None, "Docs are done"),
        ]),
        text_turn("first answer"),
        text_turn("second answer"),
        text_turn("third answer"),
        text_turn("fourth answer"),
        tool_calls_turn(&[fresh(Some(scout), "New area")]),
        text_turn("asked"),
        text_turn("fifth answer"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    runtime
        .set_seat_role_prompt(project, scout, Some("Standing rule".into()))
        .await
        .unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    database
        .execute(
            "INSERT INTO tasks(id,project_id,title,owner,requester_seat) VALUES(?1,?2,'Notes',?3,?4)",
            [
                TaskId::new().to_string(),
                project.to_string(),
                lead.to_string(),
                scout.to_string(),
            ],
        )
        .unwrap();
    let cheap = RouteId::from("cheap");
    for _ in 0..2 {
        run_team_request(&runtime, project, scout, &cheap).await;
    }
    database
        .execute(
            "UPDATE tasks SET state='cancelled' WHERE requester_seat=?1",
            [scout.to_string()],
        )
        .unwrap();
    let (old_id, old_message): (i64, String) = database.query_row(
        "SELECT t.id,t.message_json FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE r.seat_id=?1 LIMIT 1",
        [scout.to_string()], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    database
        .execute(
            "UPDATE transcripts SET message_json='{}' WHERE id=?1",
            [old_id],
        )
        .unwrap();
    run_team_request(&runtime, project, scout, &cheap).await;
    database
        .execute(
            "UPDATE transcripts SET message_json=?1 WHERE id=?2",
            rusqlite::params![old_message, old_id],
        )
        .unwrap();
    run_team_request(&runtime, project, scout, &cheap).await;
    run_team_request(&runtime, project, lead, &cheap).await;
    run_team_request(&runtime, project, scout, &cheap).await;

    provider.requests(|requests| {
        assert_eq!(
            tool_errors(&requests[1]),
            [Some("not_authorized".to_owned()), None]
        );
        let seen = |request: usize| format!("{:?}", requests[request].messages);
        // The unanswered question keeps the chat; then one task starts without it.
        assert!(seen(2).contains("first answer"));
        assert!(seen(3).contains("starts fresh") && !seen(3).contains("Docs are done"));
        assert!(!seen(3).contains("first answer") && !seen(3).contains("second answer"));
        assert!(seen(4).contains("third answer") && !seen(4).contains("second answer"));
        assert!(!seen(4).contains("starts fresh"));
        assert!(seen(7).contains("starts fresh") && !seen(7).contains("New area"));
        assert!(!seen(7).contains("fourth answer"));
        assert!(
            [3, 7]
                .iter()
                .all(|run| seen(*run).contains("Standing rule"))
        );
    });
    let runs = runtime
        .seat_transcript_runs(Some(project), scout)
        .await
        .unwrap();
    let shown: Vec<_> = runs.iter().map(|run| run.fresh_start.as_deref()).collect();
    assert_eq!(
        shown,
        [
            Some("Lead: New area"),
            None,
            Some("Scout: Docs are done"),
            None,
            None
        ]
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn seat_briefs_follow_the_creators_working_folder() {
    let root = TempDir::new().unwrap();
    let extra = TempDir::new().unwrap();
    std::fs::create_dir(root.path().join("sub")).unwrap();
    std::fs::write(root.path().join("brief.md"), "root brief").unwrap();
    std::fs::write(root.path().join("sub/brief.md"), "nested brief").unwrap();
    std::fs::write(extra.path().join("brief.md"), "added brief").unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "cwd",
            "project.set_working_directory",
            serde_json::json!({"path":"sub"}),
        )]),
        tool_calls_turn(&[
            (
                "nested",
                "project.create_seat",
                serde_json::json!({"name":"Nested", "model":"big", "instructions_path":"brief.md"}),
            ),
            (
                "named",
                "project.create_seat",
                serde_json::json!({"name":"Named", "model":"big", "instructions_path":format!("{}/brief.md", extra.path().file_name().unwrap().to_str().unwrap())}),
            ),
            (
                "no_model",
                "project.create_seat",
                serde_json::json!({"name":"No Model", "instructions_path":"brief.md"}),
            ),
            (
                "unsafe",
                "project.create_seat",
                serde_json::json!({"name":"Unsafe", "model":"big", "instructions_path":"../brief.md"}),
            ),
        ]),
        text_turn("done"),
        tool_calls_turn(&[(
            "cwd",
            "project.set_working_directory",
            serde_json::json!({"path":extra.path().file_name().unwrap().to_str().unwrap()}),
        )]),
        tool_calls_turn(&[
            (
                "added",
                "project.create_seat",
                serde_json::json!({"name":"Added", "model":"big", "instructions_path":"brief.md"}),
            ),
            (
                "missing",
                "project.create_seat",
                serde_json::json!({"name":"Missing", "model":"big", "instructions_path":"only-root.md"}),
            ),
        ]),
        text_turn("done"),
    ]));
    std::fs::write(root.path().join("only-root.md"), "wrong root brief").unwrap();
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    runtime
        .add_project_folder(project, extra.path().to_path_buf())
        .await
        .unwrap();
    for _ in 0..2 {
        run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    }
    provider.requests(|requests| {
        assert!(tool_errors(&requests[2]).ends_with(&[
            None,
            None,
            Some("seat_model_required".into()),
            Some("invalid_seat_command".into())
        ]));
        assert!(
            tool_errors(&requests[5])
                .ends_with(&[None, Some("seat_instructions_unavailable".into())])
        );
    });
    let roster = runtime.project_roster(project, 500).await.unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    for (name, brief) in [
        ("Nested", "nested brief"),
        ("Named", "added brief"),
        ("Added", "added brief"),
    ] {
        let seat = roster
            .seats
            .iter()
            .find(|seat| seat.name == name)
            .unwrap()
            .id;
        let task = TaskId::new();
        runtime
            .create_task_with_input(
                project,
                task,
                "First task".into(),
                seat,
                vec![Message::from_text(Role::User, "Start")],
            )
            .await
            .unwrap();
        let input: String = database
            .query_row(
                "SELECT input_json FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(input.contains(brief), "{input}");
        assert!(!input.contains("root brief"), "{input}");
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn seat_brief_is_read_from_creators_checkout() {
    let root = TempDir::new().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.invalid"]);
    std::fs::write(root.path().join("brief.md"), "root brief").unwrap();
    git(&["add", "brief.md"]);
    git(&["commit", "-qm", "initial"]);
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[(
            "worktree",
            "project.create_seat",
            serde_json::json!({"name":"Checkout", "model":"big", "instructions":"create a seat", "checkout":"worktree"}),
        )]),
        text_turn("done"),
        tool_calls_turn(&[(
            "child",
            "project.create_seat",
            serde_json::json!({"name":"Child", "model":"big", "instructions_path":"brief.md"}),
        )]),
        text_turn("done"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    let roster = runtime.project_roster(project, 500).await.unwrap();
    let creator = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Checkout")
        .unwrap()
        .id;
    let (folders, _) = runtime.seat_folders(project, creator).await.unwrap();
    std::fs::write(folders.root().join("brief.md"), "checkout brief").unwrap();
    run_team_request(&runtime, project, creator, &RouteId::from("cheap")).await;
    provider.requests(|requests| assert_eq!(tool_errors(&requests[3]), [None]));
    let roster = runtime.project_roster(project, 500).await.unwrap();
    let child = roster
        .seats
        .iter()
        .find(|seat| seat.name == "Child")
        .unwrap()
        .id;
    let task = TaskId::new();
    runtime
        .create_task_with_input(
            project,
            task,
            "First task".into(),
            child,
            vec![Message::from_text(Role::User, "Start")],
        )
        .await
        .unwrap();
    let database = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let input: String = database
        .query_row(
            "SELECT input_json FROM tasks WHERE id=?1",
            [task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(input.contains("checkout brief"), "{input}");
    assert!(!input.contains("root brief"), "{input}");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
