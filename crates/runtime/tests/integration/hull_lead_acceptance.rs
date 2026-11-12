use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, ProjectRelativePath, Role,
    RunId, SeatId, SeatModelRoute, SeatModelTarget, SourceRevision,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode, ToolRegistration,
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
    project: ProjectId,
    lead: SeatId,
    runtime: Runtime,
    store: Store,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
}

/// A "Garden" project whose lead runs on its own route, next to the Hull lead on the host
/// default route, so each fake provider replays one seat's turns in order whatever the
/// interleaving.
async fn garden(root: &std::path::Path) -> Garden {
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
    garden_with_providers(root, hull_provider, lead_provider).await
}

async fn garden_with_providers(
    root: &std::path::Path,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
) -> Garden {
    let project_root = root.join("garden");
    std::fs::create_dir_all(&project_root).unwrap();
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
        None,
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
        .create_project(CommandId::new(), project, "Garden".into(), project_root)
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
            SeatModelTarget::Explicit(SeatModelRoute::new("lead-route").unwrap()),
        )
        .await
        .unwrap();
    Garden {
        project,
        lead,
        runtime,
        store,
        hull_provider,
        lead_provider,
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Follow a delegated turn and its queued user reply through the public seat API."
)]
async fn lead_user_reply_keeps_the_delegated_conversation_in_context() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to":"Garden lead","text":"Plant tomatoes"}),
        ),
        text_turn("Delegated"),
    ]));
    let lead_provider = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("Should I summarize the plan?"),
            text_turn("Here is the summary."),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let Garden {
        project,
        lead,
        runtime,
        store,
        ..
    } = garden_with_providers(root.path(), hull_provider, lead_provider.clone()).await;
    let mut admitted = runtime.subscribe_run_admitted();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: SeatId::HULL_LEAD,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Get the garden planted".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("hull-route"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    let delegated = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == lead {
                break event;
            }
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let task = hull_core::TaskId::new();
    assert_ne!(Some(task), delegated.task);
    runtime
        .create_work(hull_core::CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: hull_core::Scope::of_project(project),
            title: "Yes, summarize it.".into(),
            outcome: "Yes, summarize it.".into(),
            done_condition: "Summarize the work.".into(),
            owner: lead,
            source_revision: None,
        })
        .await
        .unwrap();
    let reply = runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: lead,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Yes, summarize it.".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: Some((hull_core::Scope::of_project(project), task)),
                route: RouteId::from("lead-route"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    let hull_runtime::SeatMessageDelivery::Queued {
        started: reply_started,
        completion,
        ..
    } = reply
    else {
        panic!("reply should queue behind the active lead turn");
    };
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), reply_started)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), completion)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    lead_provider.requests(|requests| {
        let context = format!("{:?}", requests.get(1).unwrap().messages);
        assert!(
            context.contains("Plant tomatoes"),
            "delegated request missing from reply context: {context}"
        );
        assert!(
            context.contains("Should I summarize the plan?"),
            "question missing from reply context: {context}"
        );
        assert!(
            context.contains("Yes, summarize it."),
            "user reply missing from context: {context}"
        );
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(store);
}

#[tokio::test]
async fn hull_lead_reads_global_instructions_on_each_turn() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("one"),
        text_turn("two"),
    ]));
    let (route, provider_id) = route("host");
    let runtime = Runtime::new(
        Store::open(root.path().join("hull.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("host")),
            configured_routes: vec![RouteId::from("host")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    for text in ["first instructions", "updated instructions"] {
        std::fs::write(root.path().join("AGENTS.md"), text).unwrap();
        runtime
            .send_to_seat(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: SeatId::HULL_LEAD,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "hello".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("host"),
                    max_output_tokens: None,
                },
            })
            .await
            .unwrap();
    }
    provider.requests(|requests| {
        assert!(format!("{:?}", requests[0].messages).contains("first instructions"));
        assert!(format!("{:?}", requests[1].messages).contains("updated instructions"));
        assert!(!format!("{:?}", requests[1].messages).contains("first instructions"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Keeps the complete cross-seat conversation and shared transcript proof together."
)]
async fn hull_lead_delegates_to_a_project_lead_and_hears_back() {
    let root = tempfile::tempdir().unwrap();
    let Garden {
        project,
        lead,
        runtime,
        store,
        hull_provider,
        lead_provider,
    } = garden(root.path()).await;

    assert!(runtime.seat_run_state(None, lead).await.is_err());
    assert!(
        runtime
            .seat_run_state(Some(project), SeatId::HULL_LEAD)
            .await
            .is_err()
    );
    assert_eq!(
        runtime
            .seat_run_state(None, SeatId::HULL_LEAD)
            .await
            .unwrap(),
        None
    );

    let mut admitted = runtime.subscribe_run_admitted();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
            seat: SeatId::HULL_LEAD,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Get the garden planted".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                route: RouteId::from("hull-route"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    assert!(
        runtime
            .seat_run_state(None, SeatId::HULL_LEAD)
            .await
            .unwrap()
            .is_some()
    );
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
    assert_shared_host_transcript(root.path(), store.clone(), project, lead).await;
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

async fn assert_shared_host_transcript(
    root: &std::path::Path,
    store: Store,
    project: ProjectId,
    lead: SeatId,
) {
    let runtime = Runtime::new(store, root.join("artifacts"), vec![], vec![]).unwrap();
    let runs = runtime
        .seat_transcript_runs(None, SeatId::HULL_LEAD)
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .all(|run| run.task.is_none() && run.user_messages.is_empty())
    );
    let run = runs.last().unwrap().run;
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.context.target, hull_core::RunTarget::Host);
    assert_eq!(record.context.owner, SeatId::HULL_LEAD);
    assert_eq!(
        runtime
            .latest_run_for_seat(None, SeatId::HULL_LEAD)
            .await
            .unwrap(),
        Some(runs[0].run)
    );
    let first = runtime
        .transcript_content_page(None, run, None, 1, 65536)
        .await
        .unwrap();
    assert_eq!(first.project, None);
    assert!(
        first
            .blocks
            .iter()
            .any(|block| block.message.role() == Role::User)
    );
    let cursor = first.next_cursor.unwrap();
    assert_eq!(cursor.project(), None);
    let rest = runtime
        .transcript_content_page(None, run, Some(cursor), 100, 65536)
        .await
        .unwrap();
    assert_eq!(rest.snapshot_cursor, first.snapshot_cursor);
    assert!(
        rest.blocks
            .iter()
            .flat_map(|block| block.message.content())
            .any(|block| matches!(block, ContentBlock::ToolCall(_)))
    );
    assert!(
        rest.blocks
            .iter()
            .flat_map(|block| block.message.content())
            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
    );
    assert_scope_isolation(&runtime, project, lead, run, cursor).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn assert_scope_isolation(
    runtime: &Runtime,
    project: ProjectId,
    lead: SeatId,
    host_run: hull_core::RunId,
    host_cursor: hull_core::TranscriptCursor,
) {
    let project_runs = runtime
        .seat_transcript_runs(Some(project), lead)
        .await
        .unwrap();
    let project_run = project_runs[0].run;
    assert!(runtime.seat_transcript_runs(None, lead).await.is_err());
    assert!(
        runtime
            .seat_transcript_runs(Some(project), SeatId::HULL_LEAD)
            .await
            .is_err()
    );
    assert!(
        runtime
            .seat_transcript_runs(Some(ProjectId::new()), lead)
            .await
            .is_err()
    );
    runtime
        .transcript_content_page(Some(project), project_run, None, 100, 65536)
        .await
        .unwrap();
    for (scope, run, cursor) in [
        (None, project_run, None),
        (Some(project), host_run, None),
        (Some(project), project_run, Some(host_cursor)),
        (None, project_run, Some(host_cursor)),
    ] {
        assert!(
            runtime
                .transcript_content_page(scope, run, cursor, 100, 65536)
                .await
                .is_err()
        );
    }
    let project_in_host = runtime.run_record(None, project_run).await.unwrap();
    let host_in_project = runtime.run_record(Some(project), host_run).await.unwrap();
    assert!(project_in_host.is_none());
    assert!(host_in_project.is_none());
    assert!(runtime.latest_run_for_seat(None, lead).await.is_err());
}

#[tokio::test]
async fn cancelling_a_queued_seat_message_never_admits_or_calls_its_provider() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("first"), text_turn("must not run")])
            .with_gate(started.clone(), release),
    );
    let (route, provider_id) = route("host");
    let runtime = Runtime::new(
        Store::open(root.path().join("hull.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let input = |run| DeliverSeatMessageInput {
        command_id: CommandId::new(),
        seat: SeatId::HULL_LEAD,
        message: Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "hello".into(),
            }],
        ),
        execution: SeatMessageExecution {
            run,
            work: None,
            route: RouteId::from("host"),
            max_output_tokens: None,
        },
    };
    let first = RunId::new();
    let first_runtime = runtime.clone();
    let first_input = input(first);
    let mut admitted = runtime.subscribe_run_admitted();
    let mut provisional = runtime.subscribe_provisional();
    let generation = tokio::spawn(async move { first_runtime.send_to_seat(first_input).await });
    let event = admitted.recv().await.unwrap();
    assert_eq!(event.run, first);
    started.notified().await;
    let partial = loop {
        let event = provisional.recv().await.unwrap();
        if !event.text.is_empty() {
            break event;
        }
    };
    assert_eq!(partial.run, first);
    assert_eq!(partial.text, "first");
    let second = RunId::new();
    let hull_runtime::SeatMessageDelivery::Queued {
        started,
        completion,
        ..
    } = runtime.send_to_seat(input(second)).await.unwrap()
    else {
        panic!("second message must queue")
    };
    assert!(runtime.cancel_seat_message(second).await.unwrap());
    assert!(started.await.unwrap().is_err());
    assert!(completion.await.unwrap().is_err());
    assert!(!runtime.cancel_seat_message(second).await.unwrap());
    // Admission is published only after active registration, so cancellation can act immediately.
    assert!(runtime.cancel_seat_message(first).await.unwrap());
    let history = runtime
        .transcript_content_page(None, first, None, 100, 65536)
        .await
        .unwrap();
    assert!(history.blocks.iter().any(|block| {
        block.message.role() == Role::Assistant
            && block.message.content().iter().any(|content| {
                matches!(content,
                ContentBlock::Text { text } if text == "first")
            })
    }));
    assert_eq!(
        runtime
            .run_record(None, first)
            .await
            .unwrap()
            .unwrap()
            .state,
        hull_core::RunState::Cancelled
    );
    assert!(generation.await.unwrap().is_err());
    assert!(runtime.run_record(None, second).await.unwrap().is_none());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(provider.request_count(), 1);
}
