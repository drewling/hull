use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, ProjectId, ProjectRelativePath, Role, SeatId,
    SeatModelRoute, SeatModelTarget, SourceRevision,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    HostProviderRouteSettings, ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;

fn route(id: &str) -> (Route, ProviderId) {
    let provider = ProviderId::from(format!("{id}-provider").as_str());
    (
        Route::new(
            RouteId::from(id),
            provider.clone(),
            "https://example.invalid",
            "scripted-model",
            None,
        ),
        provider,
    )
}

fn user_texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message.role() == Role::User)
        .flat_map(|message| message.content().iter())
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

struct Garden {
    runtime: Runtime,
    store: Store,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
}

/// A "Garden" project whose lead runs on its own route, next to the Hull lead on the host
/// default route, so each fake provider replays one seat's turns in order whatever the
/// interleaving.
async fn garden(root: &std::path::Path) -> Garden {
    let project_root = root.join("garden");
    std::fs::create_dir_all(&project_root).unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("call-0", "list_projects", serde_json::json!({})),
        tool_turn(
            "call-1",
            "send_message",
            serde_json::json!({"to": "Garden lead", "text": "Plant tomatoes"}),
        ),
        text_turn("Delegated to the Garden lead"),
        text_turn("The Garden lead says the tomatoes are planted"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "call-2",
            "send_message",
            serde_json::json!({"to": "hull", "text": "Tomatoes planted"}),
        ),
        text_turn("Reported to Hull"),
    ]));
    let (hull_route, hull_provider_id) = route("hull-route");
    let (lead_route, lead_provider_id) = route("lead-route");
    let project = ProjectId::new();
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let registration = |id, adapter: Arc<ScriptedProvider>| ProviderRegistration {
        id,
        name: "scripted".into(),
        adapter,
    };
    let runtime = Runtime::new_with_tools(
        store.clone(),
        root.join("artifacts"),
        vec![hull_route, lead_route],
        vec![
            registration(hull_provider_id, hull_provider.clone()),
            registration(lead_provider_id, lead_provider.clone()),
        ],
        vec![
            ToolRegistration::project_send_message(project),
            ToolRegistration::project_file_read(project, project_root.clone()),
        ],
    )
    .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("hull-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("hull-route"), RouteId::from("lead-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Garden".into(),
            root: project_root,
        })
        .await
        .unwrap();
    runtime.ensure_default_project_lead(project).await.unwrap();
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    let revision = runtime
        .seat_model_selection(project, lead)
        .await
        .unwrap()
        .selection
        .revision;
    runtime
        .request_seat_model_change(
            CommandId::new(),
            project,
            lead,
            revision,
            SeatModelTarget::Explicit(SeatModelRoute::new("lead-route", source).unwrap()),
        )
        .await
        .unwrap();
    Garden {
        runtime,
        store,
        hull_provider,
        lead_provider,
    }
}

#[tokio::test]
async fn hull_lead_delegates_to_a_project_lead_and_hears_back() {
    let root = tempfile::tempdir().unwrap();
    let Garden {
        runtime,
        store,
        hull_provider,
        lead_provider,
    } = garden(root.path()).await;

    let mut admitted = runtime.subscribe_run_admitted();
    runtime
        .send_to_seat(SeatId::HULL_LEAD, "Get the garden planted".into())
        .await
        .unwrap();
    let mut hull_runs = 0;
    while hull_runs < 2 {
        let event = admitted.recv().await.unwrap();
        if event.owner == SeatId::HULL_LEAD {
            assert_eq!((event.project, event.task), (None, None));
            hull_runs += 1;
        }
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    lead_provider.requests(|requests| {
        let first = user_texts(&requests[0].messages);
        assert!(first.iter().any(|text| text.contains("Plant tomatoes")));
        assert!(first.iter().any(|text| text.contains("Hull")));
        assert!(
            requests[0]
                .tools
                .iter()
                .any(|tool| tool.name == "project.read_file")
        );
    });
    hull_provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        for request in requests {
            let mut tools: Vec<_> = request
                .tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect();
            tools.sort_unstable();
            assert_eq!(tools, ["list_projects", "send_message"]);
        }
        let listed = format!("{:?}", requests[1].messages);
        assert!(listed.contains("Garden"), "{listed}");
        let last = requests[3].messages.last().unwrap();
        assert!(user_texts(std::slice::from_ref(last))[0].contains("Tomatoes planted"));
        assert!(
            user_texts(&requests[3].messages)
                .iter()
                .any(|text| text == "Get the garden planted"),
            "the Hull lead keeps one conversation across its runs"
        );
    });
    assert_eq!(store.host_chat_history().unwrap().len(), 2);
    let connection = rusqlite::Connection::open(root.path().join("store.sqlite")).unwrap();
    let host_usage: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM usage WHERE project_id IS NULL AND seat_id = ?1",
            [SeatId::HULL_LEAD.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(host_usage, 4, "each Hull lead response records usage");
}
