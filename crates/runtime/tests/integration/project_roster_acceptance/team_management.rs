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

/// Staffing names every seat, the lead included, that has no standing instructions, and never one
/// that has its own.
#[tokio::test]
async fn staffing_flags_existing_seats_without_standing_instructions() {
    let root = TempDir::new().unwrap();
    let (project, lead, scout) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let create = |name: &str| {
        tool_calls_turn(&[
            (
                "create",
                "project.create_seat",
                serde_json::json!({"name":name,"instructions":"First task","role_prompt":"Review code"}),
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
        text_turn("done"),
        create("Editor"),
        text_turn("done"),
    ]));
    let runtime = team_fixture(&root, provider.clone(), (project, lead, scout)).await;
    let save = async |seat, text: &str| {
        runtime
            .set_seat_role_prompt(project, seat, Some(text.into()))
            .await
            .unwrap();
    };
    save(scout, "Keep this").await;
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    save(lead, "Lead well").await;
    run_team_request(&runtime, project, lead, &RouteId::from("cheap")).await;
    provider.requests(|requests| {
        for (request, first, lead_has_one) in [(1, "Lead", false), (3, "Offline", true)] {
            let results = format!("{:?}", requests[request].messages).replace('\\', "");
            let (_, notice) = results.rsplit_once("no role_prompt: ").unwrap();
            let (seats, _) = notice.split_once(". Give").unwrap();
            assert!(seats.starts_with(first), "{seats}");
            assert!(
                !seats.contains("Scout") && !seats.contains("Reviewer"),
                "{seats}"
            );
            let (_, row) = results.rsplit_once(&format!(r#"{{"id":"{lead}""#)).unwrap();
            let (row, _) = row.split_once('}').unwrap();
            let flag = format!(r#""has_role_prompt":{lead_has_one}"#);
            assert!(row.contains(&flag), "{flag}: {row}");
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
