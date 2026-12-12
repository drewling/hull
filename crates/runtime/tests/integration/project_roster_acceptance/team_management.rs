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
    let runtime = Runtime::open_with_providers(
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
                serde_json::json!({"name":" scout ","instructions":"Scout again"}),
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
        ]),
        text_turn("asked"),
        tool_calls_turn(&[(
            "remove",
            "project.remove_seat",
            serde_json::json!({"seat":scout}),
        )]),
        text_turn("done"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;

    run_team_request(&runtime, project, scout, &RouteId::from("cheap")).await;
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;

    provider.requests(|requests| {
        let removal = Some("lead_seat_removal".to_owned());
        assert_eq!(
            tool_errors(&requests[1]),
            vec![Some("seat_name_taken".to_owned()), removal.clone(), removal]
        );
        assert_eq!(tool_errors(&requests[3]), vec![None]);
    });
    let roster = runtime.project_roster(project, 500).await.unwrap();
    let names: Vec<_> = roster.seats.iter().map(|seat| seat.name.as_str()).collect();
    assert_eq!(names, ["Lead", "Offline"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn new_seats_start_on_the_chosen_or_the_creators_model() {
    let root = TempDir::new().unwrap();
    let (project, lead) = (ProjectId::new(), SeatId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "writer",
                "project.create_seat",
                serde_json::json!({"name":"Writer","instructions":"Write"}),
            ),
            (
                "clerk",
                "project.create_seat",
                serde_json::json!({"name":"Clerk","instructions":"File","model":"small","source":"alternate"}),
            ),
            (
                "overeager",
                "project.create_seat",
                serde_json::json!({"name":"Deep","instructions":"Think","model":"small","source":"alternate","effort":"max"}),
            ),
            (
                "ambiguous",
                "project.create_seat",
                serde_json::json!({"name":"Unrouted","instructions":"File","model":"small"}),
            ),
            (
                "unknown",
                "project.create_seat",
                serde_json::json!({"name":"Ghost","instructions":"Haunt","model":"nope"}),
            ),
        ]),
        text_turn("done"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, SeatId::new())).await;
    runtime
        .request_seat_model_change(project, lead, SeatModelRoute::new("strong").unwrap())
        .await
        .unwrap();

    run_team_request(&runtime, project, lead, &RouteId::from("strong")).await;

    provider.requests(|requests| {
        assert_eq!(
            tool_errors(&requests[1]),
            vec![
                None,
                None,
                Some("invalid_seat_effort".to_owned()),
                Some("ambiguous_seat_model".to_owned()),
                Some("unknown_seat_model".to_owned())
            ]
        );
        let listed = format!("{:?}", requests[1].messages);
        assert!(listed.contains("big, small"), "{listed}");
    });
    let roster = runtime.project_roster(project, 500).await.unwrap();
    for (name, route) in [("Writer", "strong"), ("Clerk", "alternate")] {
        let seat = roster.seats.iter().find(|seat| seat.name == name).unwrap();
        let selection = runtime
            .seat_model_selection(project, seat.id)
            .await
            .unwrap();
        assert_eq!(
            selection.selection.current,
            Some(SeatModelRoute::new(route).unwrap()),
            "{name}"
        );
    }
    assert!(
        !roster
            .seats
            .iter()
            .any(|seat| matches!(seat.name.as_str(), "Ghost" | "Unrouted" | "Deep"))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn tool_texts(request: &hull_runtime::testing::RecordedRequest) -> Vec<serde_json::Value> {
    request
        .messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => {
                    content.iter().find_map(|block| match block {
                        ContentBlock::Text { text } => serde_json::from_str(text).ok(),
                        _ => None,
                    })
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn roster_pages_show_each_seats_model_and_list_choices_only_on_request() {
    let root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_calls_turn(&[
            (
                "plain",
                "project.list_seats",
                serde_json::json!({"project_id":project}),
            ),
            (
                "choices",
                "project.list_seats",
                serde_json::json!({"project_id":project,"include_models":true}),
            ),
        ]),
        text_turn("listed"),
        tool_calls_turn(&[(
            "again",
            "project.list_seats",
            serde_json::json!({"project_id":project}),
        )]),
        text_turn("listed again"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    runtime
        .request_seat_model_change(project, lead, SeatModelRoute::new("strong").unwrap())
        .await
        .unwrap();

    run_team_request(&runtime, project, lead, &RouteId::from("strong")).await;
    runtime
        .request_seat_model_change(project, scout, SeatModelRoute::new("strong").unwrap())
        .await
        .unwrap();
    run_team_request(&runtime, project, lead, &RouteId::from("strong")).await;

    provider.requests(|requests| {
        assert_eq!(tool_errors(&requests[1]), vec![None, None]);
        let first = tool_texts(&requests[1]);
        let model_of = |page: &serde_json::Value, name: &str| {
            let seat = page["seats"]
                .as_array()
                .unwrap()
                .iter()
                .find(|seat| seat["name"] == name)
                .unwrap();
            (seat["model"].clone(), seat["effort"].clone())
        };
        assert_eq!(model_of(&first[0], "Lead"), ("big".into(), "high".into()));
        // Scout has no saved route, so it runs on the host default.
        assert_eq!(model_of(&first[0], "Scout"), ("small".into(), "low".into()));
        let offline = first[0]["seats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|seat| seat["name"] == "Offline")
            .unwrap();
        assert_eq!(offline.get("model"), Some(&serde_json::Value::Null));
        assert_eq!(offline.get("effort"), Some(&serde_json::Value::Null));
        assert!(first[0].get("seat_models").is_none());
        assert!(
            first[1]["seat_models"]
                .as_array()
                .is_some_and(|models| !models.is_empty())
        );
        let second = tool_texts(&requests[3]);
        assert_eq!(
            model_of(second.last().unwrap(), "Scout"),
            ("big".into(), "high".into())
        );
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn tool_result_texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                hull_core::ToolOutcome::Success { content } => {
                    content.iter().find_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The first UUID-looking token after `prefix` in the first result that starts with it.
fn id_after(results: &[String], prefix: &str) -> String {
    let text = results.iter().find(|text| text.contains(prefix)).unwrap();
    let rest = text.split(prefix).nth(1).unwrap();
    rest.chars()
        .skip_while(|c| !c.is_ascii_hexdigit() || *c == '(')
        .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect()
}

#[tokio::test]
async fn unused_pods_missions_and_slices_are_removed_by_id_without_cascading() {
    let root = TempDir::new().unwrap();
    let other_root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let other = ProjectId::new();
    let team_file = root.path().canonicalize().unwrap().join(".hull/team.toml");
    let before_removal = Arc::new(std::sync::Mutex::new(String::new()));
    let seen = before_removal.clone();
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new()).with_responder(move |call, messages| {
            let results = tool_result_texts(messages);
            match call {
                0 => tool_calls_turn(&[
                    ("pod", "project.create_pod", serde_json::json!({"name":"Scratch pod"})),
                    ("mission", "project.create_mission", serde_json::json!({"name":"Scratch mission"})),
                ]),
                1 => tool_calls_turn(&[
                    (
                        "slice",
                        "project.create_slice",
                        serde_json::json!({"mission_id": id_after(&results, "Created mission "), "name":"Scratch slice"}),
                    ),
                    (
                        "helper",
                        "project.create_seat",
                        serde_json::json!({"name":"Helper","instructions":"Help","pod": id_after(&results, "Created pod ")}),
                    ),
                ]),
                2 => {
                    *seen.lock().unwrap() = std::fs::read_to_string(&team_file).unwrap_or_default();
                    let (pod, mission) = (
                        id_after(&results, "Created pod "),
                        id_after(&results, "Created mission "),
                    );
                    tool_calls_turn(&[
                        ("wrong-project", "project.remove_team_object", serde_json::json!({"project_id": other, "kind":"pod", "id": pod})),
                        ("busy-mission", "project.remove_team_object", serde_json::json!({"kind":"mission", "id": mission})),
                        ("busy-pod", "project.remove_team_object", serde_json::json!({"kind":"pod", "id": pod})),
                        ("by-name", "project.remove_team_object", serde_json::json!({"kind":"pod", "id": "Scratch pod"})),
                    ])
                }
                3 => {
                    let (pod, mission, slice) = (
                        id_after(&results, "Created pod "),
                        id_after(&results, "Created mission "),
                        id_after(&results, "Created slice "),
                    );
                    tool_calls_turn(&[
                        ("slice-gone", "project.remove_team_object", serde_json::json!({"kind":"slice", "id": slice})),
                        ("mission-gone", "project.remove_team_object", serde_json::json!({"kind":"mission", "id": mission})),
                        ("helper-gone", "project.remove_seat", serde_json::json!({"seat": id_after(&results, "Created seat Helper (")})),
                        ("pod-gone", "project.remove_team_object", serde_json::json!({"kind":"pod", "id": pod})),
                    ])
                }
                _ => text_turn("done"),
            }
        }),
    );
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    runtime
        .create_project(other, "Other".into(), other_root.path().to_path_buf())
        .await
        .unwrap();

    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;

    provider.requests(|requests| {
        assert_eq!(
            tool_errors(&requests[4]),
            [
                None,
                None,
                None,
                None, // create pod, mission, slice, seat
                Some("pod_not_found".to_owned()),
                Some("team_object_in_use".to_owned()),
                Some("team_object_in_use".to_owned()),
                Some("invalid_team_command".to_owned()),
                None,
                None,
                None,
                None, // slice, mission, seat, pod removed in reverse order
            ]
        );
    });
    let team = std::fs::read_to_string(root.path().canonicalize().unwrap().join(".hull/team.toml"))
        .unwrap();
    assert!(before_removal.lock().unwrap().contains("Scratch mission"));
    assert!(
        !team.contains("Scratch") && !team.contains("Helper"),
        "{team}"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
