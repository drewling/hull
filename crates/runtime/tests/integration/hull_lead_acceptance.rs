use hull_core::{
    CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, SeatId, SeatModelRoute,
    TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;

pub(crate) mod host_away;
mod project_chat;
mod rewind;
mod sender_frame;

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

#[tokio::test]
async fn host_message_rejects_previous_uuid_when_store_selects_another_seat() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("hull.sqlite");
    let store = Store::open(&path).unwrap();
    let previous = store.hull_seat_id();
    drop(store);
    let alternate = SeatId::new();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE seats SET id=?1 WHERE project_id IS NULL AND role='lead'",
            [alternate.to_string()],
        )
        .unwrap();
    drop(connection);
    let runtime = Runtime::open_local(root.path()).await.unwrap();
    assert_eq!(runtime.hull_seat_id(), alternate);
    let result = runtime
        .send_to_seat(crate::chat_input(previous, "unused", RunId::new(), "hello"))
        .await;
    assert!(matches!(
        result,
        Err(hull_runtime::RuntimeError::InvalidSeatMessage)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn host_question_runtime(
    root: &std::path::Path,
    provider: Arc<ScriptedProvider>,
    id: &str,
) -> Runtime {
    let (route, provider_id) = route(id);
    Runtime::open_with_providers(
        root,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn hull_prompt_is_sent_but_not_saved_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("First answer"),
        text_turn("Second answer"),
    ]));
    for (index, text) in ["First question", "Continue"].iter().enumerate() {
        let runtime = host_question_runtime(root.path(), provider.clone(), "prompt-test").await;
        let run = RunId::new();
        crate::tell_seat(&runtime, runtime.hull_seat_id(), "prompt-test", run, text).await;
        let transcript = runtime
            .transcript_page(None, run, None, 100, 65536)
            .await
            .unwrap();
        assert!(
            !transcript
                .blocks
                .iter()
                .any(|block| hull_runtime::is_default_seat_system_message(&block.message))
        );
        provider.requests(|requests| {
            let messages = &requests[index].messages;
            assert!(
                messages
                    .iter()
                    .any(hull_runtime::is_default_seat_system_message)
            );
            if index == 1 {
                assert!(format!("{messages:?}").contains("First answer"));
            }
        });
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);
    }
}

#[tokio::test]
async fn ask_user_accepts_paragraph_breaks_and_names_validation_failures() {
    use hull_runtime::{DecisionInboxFilter, DecisionReadContext};
    let root = tempfile::tempdir().unwrap();
    let multiline_question = "Which version should we ship?\n\nThis changes the migration date.";
    let control_question = "Which version should we ship?\u{0007}";
    let provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, _| match call {
                0 => tool_turn(
                    "ask-linebreak",
                    "project.ask_user",
                    serde_json::json!({
                        "question": multiline_question,
                        "options": ["Keep this release", "Wait for migration notes"]
                    }),
                ),
                1 => tool_turn(
                    "ask-control",
                    "project.ask_user",
                    serde_json::json!({
                        "question": control_question,
                        "options": ["Option A", "Option B"]
                    }),
                ),
                2 => text_turn("Control-character question refused"),
                3 => tool_turn(
                    "ask-option-control",
                    "project.ask_user",
                    serde_json::json!({
                        "question": "Which option?",
                        "options": ["One\tline", "Two"]
                    }),
                ),
                4 => text_turn("Control-character option refused"),
                5 => tool_turn(
                    "ask-host-file",
                    "project.ask_user",
                    serde_json::json!({
                        "question": "Choose?",
                        "options": ["A", "B"],
                        "references": [{"kind": "project_file", "target": "secret.txt", "label": "secret"}]
                    }),
                ),
                6 => text_turn("Host project-file reference refused"),
                7 => tool_turn(
                    "ask-no-question",
                    "project.ask_user",
                    serde_json::json!({"options": ["A", "B"]}),
                ),
                8 => text_turn("Missing question refused"),
                9 => tool_turn(
                    "ask-no-options",
                    "project.ask_user",
                    serde_json::json!({"question": "Choose?"}),
                ),
                10 => tool_turn(
                    "ask-project-linebreak",
                    "project.ask_user",
                    serde_json::json!({
                        "question": multiline_question,
                        "options": ["Keep this release", "Wait for migration notes"]
                    }),
                ),
                _ => text_turn("Unexpected ask_user call"),
            }),
    );
    let runtime = host_question_runtime(root.path(), provider.clone(), "ask-user-validation").await;
    let runs: [RunId; 6] = std::array::from_fn(|_| RunId::new());
    for (run, text) in runs.iter().copied().zip([
        "Ask the multiline question",
        "Ask the control-character question",
        "Ask about the control-character option",
        "Ask with a project-file reference",
        "Ask without a question",
        "Ask without options",
    ]) {
        crate::tell_seat(
            &runtime,
            SeatId::HULL_LEAD,
            "ask-user-validation",
            run,
            text,
        )
        .await;
    }

    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    let inbox = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(inbox.decisions.len(), 2);
    assert!(
        inbox
            .decisions
            .iter()
            .any(|decision| decision.request.question == multiline_question)
    );
    assert!(
        inbox
            .decisions
            .iter()
            .any(|decision| decision.request.question == "Choose?"
                && decision.request.response_options.is_empty())
    );
    let transcript = runtime
        .transcript_page(None, runs[0], None, 100, 65536)
        .await
        .unwrap();
    assert!(
        transcript
            .blocks
            .iter()
            .any(
                |record| record.message.content().iter().any(|block| matches!(block,
                    ContentBlock::ToolCall(call) if call.name() == "project.ask_user"
                        && call.arguments()["question"].as_str() == Some(multiline_question)
                ))
            )
    );

    for (run, expected_reason) in [
        (
            runs[1],
            "Question text may contain line breaks, but no other control characters.",
        ),
        (
            runs[2],
            "Option labels must not contain control characters.",
        ),
        (
            runs[3],
            "project_file references require a project-scoped run",
        ),
        (runs[4], "`question` is required"),
    ] {
        let transcript = runtime
            .transcript_page(None, run, None, 100, 65536)
            .await
            .unwrap();
        let error = transcript
            .blocks
            .iter()
            .flat_map(|record| record.message.content())
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    hull_core::ToolOutcome::Error { code, message }
                        if code == "invalid_arguments" || code == "invalid_tool_arguments" =>
                    {
                        Some(message.as_str())
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("ask_user should record its validation reason");
        assert!(error.contains(expected_reason), "{error}");
    }
    let project = ProjectId::new();
    let project_root = root.path().join("ask-user-project");
    std::fs::create_dir_all(&project_root).unwrap();
    runtime
        .create_project(project, "Ask user project".into(), project_root)
        .await
        .unwrap();
    let (project_seat, project_task, project_run) = (SeatId::new(), TaskId::new(), RunId::new());
    runtime
        .create_seat(project, project_seat, "Reviewer".into(), "reviewer".into())
        .await
        .unwrap();
    runtime
        .create_task(project, project_task, "Review choices".into(), project_seat)
        .await
        .unwrap();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: project_seat,
            message: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Ask the same multiline question".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: project_run,
                work: Some((hull_core::Scope::of_project(project), project_task)),
                route: RouteId::from("ask-user-validation"),
                max_output_tokens: Some(512),
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let project_context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let project_inbox = runtime
        .decision_inbox_page(
            &project_context,
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(project_inbox.decisions.len(), 1);
    assert_eq!(
        project_inbox.decisions[0].request.question,
        multiline_question
    );
    assert_eq!(provider.request_count(), 11);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
        notice("call-2", "hull", "Planting is underway"),
        text_turn("Tomatoes planted"),
    ]));
    garden_with_providers(root, hull_provider, lead_provider).await
}

async fn garden_with_providers(
    root: &std::path::Path,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
) -> Garden {
    garden_with_project(ProjectId::new(), root, hull_provider, lead_provider).await
}

/// Like `garden_with_providers`, for tests whose scripted tool calls must name the project ID.
async fn garden_with_project(
    project: ProjectId,
    root: &std::path::Path,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
) -> Garden {
    garden_with_extra_route(project, root, hull_provider, lead_provider, None).await
}

/// Like `garden_with_project`, with a third "extra-route" for a seat that needs its own script.
async fn garden_with_extra_route(
    project: ProjectId,
    root: &std::path::Path,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
    extra_provider: Option<Arc<ScriptedProvider>>,
) -> Garden {
    let project_root = root.join("garden");
    std::fs::create_dir_all(&project_root).unwrap();
    let (hull_route, hull_provider_id) = route("hull-route");
    let (lead_route, lead_provider_id) = route("lead-route");
    let (extra_route, extra_provider_id) = route("extra-route");
    let registration = |id, adapter: Arc<ScriptedProvider>| ProviderRegistration {
        id,
        name: "scripted".into(),
        adapter,
    };
    let mut routes = vec![hull_route, lead_route];
    let mut providers = vec![
        registration(hull_provider_id, hull_provider.clone()),
        registration(lead_provider_id, lead_provider.clone()),
    ];
    let mut configured_routes = vec![RouteId::from("hull-route"), RouteId::from("lead-route")];
    if let Some(extra) = extra_provider {
        routes.push(extra_route);
        providers.push(registration(extra_provider_id, extra));
        configured_routes.push(RouteId::from("extra-route"));
    }
    let runtime = Runtime::open_with_tools(
        root,
        routes,
        providers,
        vec![
            ToolRegistration::project_send_message(project),
            ToolRegistration::project_file_read(project),
        ],
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("hull-route")),
            configured_routes,
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
        .create_project(project, "Garden".into(), project_root)
        .await
        .unwrap();
    runtime.ensure_default_project_lead(project).await.unwrap();
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    runtime
        .request_seat_model_change(project, lead, SeatModelRoute::new("lead-route").unwrap())
        .await
        .unwrap();
    Garden {
        project,
        lead,
        runtime,
        hull_provider,
        lead_provider,
    }
}

async fn ask_hull_to_contact_project(runtime: &Runtime) {
    crate::tell_seat(
        runtime,
        runtime.hull_seat_id(),
        "hull-route",
        RunId::new(),
        "Ask the project lead for help",
    )
    .await;
}

#[tokio::test]
async fn project_id_alone_delegates_to_the_designated_lead_even_with_duplicate_names() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let host = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"project_id": project, "text": "Please help"}),
        ),
        text_turn("Delegated"),
        text_turn("Ready to help"),
    ]));
    let garden = garden_with_providers(
        root.path(),
        host.clone(),
        Arc::new(ScriptedProvider::new(Vec::new())),
    )
    .await;
    let project_root = root.path().join("second-garden");
    std::fs::create_dir_all(&project_root).unwrap();
    garden
        .runtime
        .create_project(project, "Garden".into(), project_root)
        .await
        .unwrap();
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    ask_hull_to_contact_project(&garden.runtime).await;
    let received = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.project == Some(project) {
                break event;
            }
        }
    })
    .await
    .expect("the project lead must receive the message");
    let designation = garden
        .runtime
        .project_lead_designation(project)
        .await
        .unwrap();
    assert_eq!(designation.seat, Some(received.owner));
    assert_eq!(
        garden
            .runtime
            .project_lead_designation(garden.project)
            .await
            .unwrap()
            .seat,
        Some(garden.lead)
    );
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    host.requests(|requests| {
        assert!(requests.iter().any(|request| {
            format!("{:?}", request.messages).contains("You lead this project's team of AI agents")
        }))
    });
}

async fn lead_question_answered(
    after_answer: Vec<hull_runtime::testing::Turn>,
) -> (
    tempfile::TempDir,
    Runtime,
    ProjectId,
    hull_core::TaskId,
    Arc<ScriptedProvider>,
    Arc<ScriptedProvider>,
) {
    use hull_core::{
        Actor, AnswerOrigin, DecisionAnswer, DecisionResponsePayload, DecisionValue, RunState,
        Timestamp, WakeId,
    };
    use hull_runtime::{
        AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, WakeDispatchInput,
        WakeDispatchOutcome,
    };
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to":"Garden lead","text":"Plant tomatoes"}),
        ),
        text_turn("Delegated"),
        text_turn("Garden lead reports the tomatoes are planted"),
    ]));
    let mut lead_script = vec![tool_turn(
        "ask",
        "project.ask_user",
        serde_json::json!({"question":"Should I plant tomatoes?","options":["Yes", "No"]}),
    )];
    lead_script.extend(after_answer);
    let lead_provider = Arc::new(ScriptedProvider::new(lead_script));
    let Garden {
        project,
        lead,
        runtime,
        ..
    } = garden_with_providers(root.path(), hull_provider.clone(), lead_provider.clone()).await;
    let mut changes = runtime.subscribe_changes();
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    let host_run = RunId::new();
    runtime
        .send_to_seat(crate::chat_input(
            runtime.hull_seat_id(),
            "hull-route",
            host_run,
            "Get the garden planted",
        ))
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
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let hull_runtime::RuntimeChange::Run(change) = changes.recv().await.unwrap() else {
                continue;
            };
            if change.run == delegated.run && change.state == Some(RunState::Completed) {
                break;
            }
        }
    })
    .await
    .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let inbox = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let question = &inbox.decisions[0].request;
    assert_eq!(question.origin.requester, lead);
    let delegated_task = runtime
        .run_record(delegated.project, delegated.run)
        .await
        .unwrap()
        .unwrap()
        .context
        .task();
    assert_eq!(question.origin.task, delegated_task);
    let option = question
        .response_options
        .iter()
        .find(|option| option.label == "Yes")
        .unwrap();
    let wake = WakeId::new();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision: question.id,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option.id,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Yes".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: Some(wake),
    };
    runtime.answer_decision(answer.clone()).await.unwrap();
    runtime.answer_decision(answer).await.unwrap();
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .unwrap();
    assert!(
        matches!(outcome, WakeDispatchOutcome::Dispatched { wake: dispatched } if dispatched == wake),
        "continuation was not dispatched: {outcome:?}"
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == runtime.hull_seat_id() && event.run != host_run {
                break;
            }
        }
    })
    .await
    .unwrap();
    (
        root,
        runtime,
        project,
        delegated_task.unwrap(),
        hull_provider,
        lead_provider,
    )
}

#[tokio::test]
async fn delegated_lead_question_resumes_after_inbox_answer_and_reports_to_hull() {
    let (_root, runtime, project, task, hull_provider, lead_provider) =
        lead_question_answered(vec![text_turn("Tomatoes planted")]).await;
    let completed = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert!(
        completed.completion.is_some(),
        "the lead's completed final answer closes its delegated work"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(lead_provider.request_count(), 2);
    assert_eq!(hull_provider.request_count(), 3);
    lead_provider.requests(|requests| {
        let context = format!("{:?}", requests[1].messages);
        assert!(context.contains("Plant tomatoes"));
        assert!(context.contains("Yes"));
    });
    hull_provider.requests(|requests| {
        assert!(format!("{:?}", requests[2].messages).contains("Tomatoes planted"));
    });
}

#[tokio::test]
async fn lead_final_answer_after_inbox_answer_reaches_hull_once() {
    let (_root, runtime, _, _, hull_provider, lead_provider) =
        lead_question_answered(vec![text_turn("Tomatoes planted")]).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(lead_provider.request_count(), 2);
    assert_eq!(
        hull_provider.request_count(),
        3,
        "one delegation, one report to the user, and no reply to the reply"
    );
    hull_provider.requests(|requests| {
        let context = format!("{:?}", requests[2].messages);
        assert_eq!(
            context.matches("Reply to your message").count(),
            1,
            "the answer is delivered once"
        );
    });
}

#[tokio::test]
async fn seat_question_answered_in_inbox_still_replies_to_the_requesting_seat_once() {
    use hull_core::{
        Actor, AnswerOrigin, DecisionAnswer, DecisionResponsePayload, DecisionValue, SeatId,
        Timestamp, WakeId,
    };
    use hull_runtime::{
        AnswerDecisionInput, DecisionInboxFilter, DecisionReadContext, WakeDispatchInput,
    };
    let root = tempfile::tempdir().unwrap();
    let planter_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "ask",
            "project.ask_user",
            serde_json::json!({"question":"Should I plant tomatoes?","options":["Yes", "No"]}),
        ),
        text_turn("Tomatoes planted"),
    ]));
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to":"Garden lead","text":"Get the tomatoes planted"}),
        ),
        text_turn("Delegated"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to":"Planter","text":"Plant tomatoes"}),
        ),
        text_turn("Asked the Planter"),
        text_turn("Noted the reply"),
    ]));
    let Garden {
        project,
        lead,
        runtime,
        ..
    } = garden_with_extra_route(
        ProjectId::new(),
        root.path(),
        hull_provider,
        lead_provider.clone(),
        Some(planter_provider.clone()),
    )
    .await;
    let planter = SeatId::new();
    runtime
        .create_seat(project, planter, "Planter".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .request_seat_model_change(
            project,
            planter,
            SeatModelRoute::new("extra-route").unwrap(),
        )
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    runtime
        .send_to_seat(crate::chat_input(
            runtime.hull_seat_id(),
            "hull-route",
            RunId::new(),
            "Get the tomatoes planted",
        ))
        .await
        .unwrap();
    let asked = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = admitted.recv().await.unwrap();
            if event.owner == planter {
                break event;
            }
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let hull_runtime::RuntimeChange::Run(change) = changes.recv().await.unwrap() else {
                continue;
            };
            if change.run == asked.run && change.state == Some(hull_core::RunState::Completed) {
                break;
            }
        }
    })
    .await
    .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let question = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let inbox = runtime
                .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
                .await
                .unwrap();
            if let Some(decision) = inbox.decisions.into_iter().next() {
                break decision.request;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(question.origin.requester, planter);
    let wake = WakeId::new();
    runtime
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: question.id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: question
                    .response_options
                    .iter()
                    .find(|option| option.label == "Yes")
                    .unwrap()
                    .id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Yes".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(wake),
        })
        .await
        .unwrap();
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 10)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    runtime
        .dispatch_wake(WakeDispatchInput {
            project: Some(project),
            wake: wakes[0].clone(),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if admitted.recv().await.unwrap().owner == lead {
                break;
            }
        }
    })
    .await
    .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(planter_provider.request_count(), 2);
    assert_eq!(
        lead_provider.request_count(),
        3,
        "delegation, then the Planter's reply, with no reply to the reply"
    );
    lead_provider.requests(|requests| {
        let reply = format!("{:?}", requests[2].messages);
        assert_eq!(
            reply.matches("Reply to your message").count(),
            1,
            "one delivery"
        );
        assert!(reply.contains("Tomatoes planted"));
    });
}

fn seed_scoped_recipients(
    root: &std::path::Path,
    project: ProjectId,
    other: ProjectId,
    worker: SeatId,
) {
    let root = root.canonicalize().unwrap();
    let store = Store::open(root.join("hull.sqlite")).unwrap();
    for (project, name, folder) in [(project, "Garden", "garden"), (other, "Other", "other")] {
        let path = root.join(folder);
        std::fs::create_dir_all(&path).unwrap();
        store.create_project(project, name, &path).unwrap();
    }
    store
        .create_seat(project, worker, "Planter", "worker")
        .unwrap();
    store
        .create_seat(other, SeatId::new(), "Planter", "worker")
        .unwrap();
    // Keep the over-limit rosters without rewriting their team files for every filler seat.
    for project in [project, other] {
        for _ in 0..500 {
            store
                .create_seat(project, SeatId::new(), "Extra", "worker")
                .unwrap();
        }
    }
    store
        .create_seat(other, SeatId::new(), "Planter", "worker")
        .unwrap();
}

fn scoped_message_provider(
    project: ProjectId,
    other: ProjectId,
    worker: SeatId,
) -> Arc<ScriptedProvider> {
    Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "bad-lead",
            "send_message",
            serde_json::json!({"project_id":"private", "text":"Skip"}),
        ),
        tool_turn(
            "bad-project",
            "send_message",
            serde_json::json!({"project_id":"private", "to":"Planter", "text":"Skip"}),
        ),
        tool_turn(
            "bad-seat",
            "send_message",
            serde_json::json!({"project_id":project, "seat_id":"private", "text":"Skip"}),
        ),
        tool_turn(
            "unknown",
            "send_message",
            serde_json::json!({"project_id":ProjectId::new(), "text":"Skip"}),
        ),
        tool_turn(
            "scoped",
            "send_message",
            serde_json::json!({"project_id": project, "to": "planter", "text": "Water"}),
        ),
        tool_turn(
            "ambiguous",
            "send_message",
            serde_json::json!({"project_id": other, "to": "Planter", "text": "Do not send"}),
        ),
        tool_turn(
            "missing",
            "send_message",
            serde_json::json!({"project_id": project, "to": "Missing", "text": "Do not send"}),
        ),
        tool_turn(
            "wrong-project",
            "send_message",
            serde_json::json!({"project_id": other, "to": "Lead", "text": "Do not send"}),
        ),
        tool_turn(
            "mixed",
            "send_message",
            serde_json::json!({"project_id": project, "seat_id": worker, "to": "Planter", "text": "Do not send"}),
        ),
        text_turn("Done"),
    ]))
}

#[tokio::test]
async fn project_scoped_message_names_do_not_cross_projects_or_guess() {
    let root = tempfile::tempdir().unwrap();
    let (project, other, worker) = (ProjectId::new(), ProjectId::new(), SeatId::new());
    let hull_provider = scoped_message_provider(project, other, worker);
    let lead_provider = Arc::new(ScriptedProvider::new(vec![text_turn("Watering")]));
    seed_scoped_recipients(root.path(), project, other, worker);
    let garden = garden_with_project(project, root.path(), hull_provider, lead_provider).await;
    garden
        .runtime
        .request_seat_model_change(project, worker, SeatModelRoute::new("lead-route").unwrap())
        .await
        .unwrap();
    let Garden {
        runtime,
        hull_provider,
        lead_provider,
        ..
    } = garden;
    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    tell_hull(&runtime, "Send scoped messages").await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while admitted.recv().await.unwrap().owner != worker {}
    })
    .await
    .expect("the selected worker must receive the message");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    while let Ok(start) = admitted.try_recv() {
        assert_eq!(
            start.owner,
            runtime.hull_seat_id(),
            "rejected targets must not start another run"
        );
    }
    assert_eq!(lead_provider.request_count(), 1);
    hull_provider.requests(|requests| {
        let schema = requests[0]
            .tools
            .iter()
            .find(|tool| tool.name == "send_message")
            .unwrap()
            .schema
            .to_string();
        assert!(schema.contains("either to (the seat name) or seat_id"));
        for (index, expected) in [
            (1, "`project_id` from list_projects"),
            (2, "`project_id` from list_projects"),
            (3, "`seat_id` from project.list_seats"),
            (4, "unknown_project"),
            (5, "Message accepted for delivery"),
            (6, "unknown_recipient"),
            (7, "unknown_recipient"),
            (8, "unknown_recipient"),
            (9, "invalid_message"),
        ] {
            let result = requests[index]
                .messages
                .iter()
                .flat_map(Message::content)
                .filter_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(format!("{:?}", result.outcome())),
                    _ => None,
                })
                .next_back()
                .unwrap();
            assert!(!result.contains("private"));
            assert!(result.contains(expected), "{result}");
        }
    });
}

/// Sends one user message to the Hull chat and waits for its turn to finish.
async fn tell_hull(runtime: &Runtime, text: &str) {
    crate::tell_seat(
        runtime,
        runtime.hull_seat_id(),
        "hull-route",
        RunId::new(),
        text,
    )
    .await;
}

#[tokio::test]
async fn hull_lead_delegates_to_a_project_lead_and_hears_back() {
    let root = tempfile::tempdir().unwrap();
    let Garden {
        project,
        lead,
        runtime,
        hull_provider,
        lead_provider,
        ..
    } = garden(root.path()).await;

    assert!(runtime.active_seat_run(None, lead).await.is_err());
    assert!(
        runtime
            .active_seat_run(Some(project), runtime.hull_seat_id())
            .await
            .is_err()
    );
    assert_eq!(
        runtime
            .active_seat_run(None, runtime.hull_seat_id())
            .await
            .unwrap(),
        None
    );

    let mut admitted = hull_runtime::testing::run_starts(&runtime);
    let host_delivery = runtime
        .send_to_seat(crate::chat_input(
            runtime.hull_seat_id(),
            "hull-route",
            RunId::new(),
            "Get the garden planted",
        ))
        .await
        .unwrap();
    let host_started = host_delivery.admitted.await;
    let host_start = host_started.unwrap().unwrap();
    assert_eq!(host_start.owner, runtime.hull_seat_id());
    let mut hull_runs = 0;
    let mut delegated_task = None;
    while hull_runs < 2 {
        let event = admitted.recv().await.unwrap();
        if event.owner == lead {
            delegated_task = runtime
                .run_record(event.project, event.run)
                .await
                .unwrap()
                .unwrap()
                .context
                .task();
        }
        if event.owner == runtime.hull_seat_id() {
            assert_eq!(event.project, None);
            assert_eq!(
                runtime
                    .run_record(event.project, event.run)
                    .await
                    .unwrap()
                    .unwrap()
                    .context
                    .task(),
                None
            );
            hull_runs += 1;
        }
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    lead_provider.requests(|requests| {
        let guidance = format!("{:?}", requests[0].messages);
        assert!(guidance.contains("goes back to whoever sent you the message automatically"));
        let first = user_texts(&requests[0].messages);
        assert_eq!(
            first
                .iter()
                .filter(|text| text.contains("Plant tomatoes"))
                .count(),
            1
        );
        assert!(first.iter().any(|text| text.contains("Hull")));
        assert!(
            requests[0]
                .messages
                .iter()
                .any(|message| message.sender_label() == Some("Hull"))
        );
        assert!(
            requests[0]
                .tools
                .iter()
                .any(|tool| tool.name == "project.ask_user")
        );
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
            for name in ["list_projects", "send_message"] {
                assert!(request.tools.iter().any(|tool| tool.name == name));
            }
        }
        let listed = format!("{:?}", requests[1].messages);
        assert!(listed.contains("Garden"), "{listed}");
        assert!(
            listed.contains("lead_id") && listed.contains(&lead.to_string()),
            "{listed}"
        );
        let after_send = format!("{:?}", requests[2].messages);
        assert!(
            after_send.contains(r#"\"recipient\":\"Garden lead\""#),
            "{after_send}"
        );
        assert!(
            after_send.contains(&format!(r#"\"seat\":\"{lead}\""#)),
            "{after_send}"
        );
        assert!(
            after_send.contains(&format!(r#"\"task\":\"{}\""#, delegated_task.unwrap())),
            "{after_send}"
        );
        assert!(
            after_send.contains("Do not resend while waiting for a reply"),
            "{after_send}"
        );
        let last = requests[3].messages.last().unwrap();
        assert!(user_texts(std::slice::from_ref(last))[0].contains("Tomatoes planted"));
        assert!(
            user_texts(&requests[3].messages)
                .iter()
                .any(|text| text == "Get the garden planted"),
            "the Hull lead keeps one conversation across its runs"
        );
    });
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    assert_eq!(store.host_chat_history().unwrap().len(), 2);
    drop(store);
    assert_shared_host_transcript(root.path(), project, lead).await;
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let host_usage: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM usage WHERE project_id IS NULL AND seat_id = ?1",
            [runtime.hull_seat_id().to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(host_usage, 4, "each Hull lead response records usage");
}

#[tokio::test]
async fn a_lead_that_only_answers_in_text_still_reaches_hull() {
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to": "Garden lead", "text": "How many beds?"}),
        ),
        text_turn("Asked the Garden lead"),
        text_turn("The Garden lead says there are 2 beds"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![text_turn("There are 2 beds.")]));
    let garden = garden_with_providers(root.path(), hull_provider.clone(), lead_provider).await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    tell_hull(&garden.runtime, "How many beds are in the garden?").await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut hull_runs = 0;
        while hull_runs < 2 {
            if admitted.recv().await.unwrap().owner == garden.runtime.hull_seat_id() {
                hull_runs += 1;
            }
        }
    })
    .await
    .expect("the lead's final answer starts a Hull run");
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    hull_provider.requests(|requests| {
        assert_eq!(
            requests.len(),
            3,
            "Hull does not answer the reply back to the lead"
        );
        let reply = user_texts(std::slice::from_ref(requests[2].messages.last().unwrap()));
        assert!(
            reply[0].contains("Reply to your message")
                && reply[0].contains("How many beds?")
                && reply[0].contains("There are 2 beds."),
            "{reply:?}"
        );
    });
}

/// A Garden whose lead can pass work to a "Counter" seat running `counter`'s script.
async fn garden_with_counter(
    root: &std::path::Path,
    hull_provider: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
    counter: Arc<ScriptedProvider>,
) -> Garden {
    let garden = garden_with_extra_route(
        ProjectId::new(),
        root,
        hull_provider,
        lead_provider,
        Some(counter),
    )
    .await;
    let counter = SeatId::new();
    garden
        .runtime
        .create_seat(garden.project, counter, "Counter".into(), "worker".into())
        .await
        .unwrap();
    garden
        .runtime
        .request_seat_model_change(
            garden.project,
            counter,
            SeatModelRoute::new("extra-route").unwrap(),
        )
        .await
        .unwrap();
    garden
}

/// Waits until `seat` has started `count` runs.
async fn wait_for_runs(
    admitted: &mut hull_runtime::testing::RunStarts,
    seat: SeatId,
    count: usize,
) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut runs = 0;
        while runs < count {
            if admitted.recv().await.unwrap().owner == seat {
                runs += 1;
            }
        }
    })
    .await
    .expect("the seat must start its runs");
}

/// Releases one gated call each time `provider` has made the next number of calls in `calls`, so
/// each message it sends arrives during that call and gets a turn of its own.
async fn follow_calls(
    provider: &ScriptedProvider,
    calls: std::ops::Range<usize>,
    started: &tokio::sync::Notify,
    release: &tokio::sync::Notify,
) {
    for count in calls {
        started.notified().await;
        while provider.request_count() < count {
            tokio::task::yield_now().await;
        }
        release.notify_one();
    }
}

fn notice(id: &str, to: &str, text: &str) -> hull_runtime::testing::Turn {
    tool_turn(
        id,
        "send_message",
        serde_json::json!({"to": to, "text": text, "no_reply": true, "requires_work": false}),
    )
}

fn tell(id: &str, to: &str, text: &str) -> hull_runtime::testing::Turn {
    tool_turn(
        id,
        "send_message",
        serde_json::json!({"to": to, "text": text}),
    )
}

#[tokio::test]
async fn a_result_the_lead_passed_on_reaches_hull_once() {
    use tokio::sync::Notify;

    let root = tempfile::tempdir().unwrap();
    let reply_started = Arc::new(Notify::new());
    let release_reply = Arc::new(Notify::new());
    let hull_provider = Arc::new(
        ScriptedProvider::new(vec![
            tell("delegate", "Garden lead", "Wait for a verified bed count"),
            text_turn("Asked the Garden lead"),
            text_turn("The Garden lead verified 2 beds"),
        ])
        .with_gate_at_call(2, reply_started.clone(), release_reply.clone()),
    );
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Counter", "Count the beds"),
        text_turn("I've asked the Counter"),
        text_turn("Count only raised beds"),
        text_turn("Verified: 2 beds"),
    ]));
    // The Counter asks the lead a question first: the lead's answer goes back to the Counter.
    // Each of its messages is sent during the lead's last call, so each gets a turn of its own.
    let (counter_started, release_counter) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let counter_provider = Arc::new(
        ScriptedProvider::new(vec![
            tell("ask", "Lead", "Raised beds only?"),
            text_turn("Waiting for the lead"),
            text_turn("2 beds"),
        ])
        .with_gate(counter_started.clone(), release_counter.clone()),
    );
    let garden = garden_with_counter(
        root.path(),
        hull_provider.clone(),
        lead_provider.clone(),
        counter_provider.clone(),
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            tell_hull(&garden.runtime, "How many beds? Wait until it is verified."),
            async {
                follow_calls(&lead_provider, 2..5, &counter_started, &release_counter).await;
                reply_started.notified().await;
                release_reply.notify_one();
            }
        );
    })
    .await
    .expect("the lead's result must reach Hull");
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(lead_provider.request_count(), 4);
    assert_eq!(counter_provider.request_count(), 3);
    counter_provider.requests(|requests| {
        assert!(format!("{:?}", requests[2].messages).contains("Count only raised beds"));
    });
    hull_provider.requests(|requests| {
        assert_eq!(requests.len(), 3, "one reply reaches Hull");
        let reply = user_texts(std::slice::from_ref(requests[2].messages.last().unwrap()));
        assert!(
            reply[0].contains("Wait for a verified bed count")
                && reply[0].contains("Verified: 2 beds"),
            "{reply:?}"
        );
        let seen = format!("{:?}", requests[2].messages);
        assert!(!seen.contains("I've asked the Counter") && !seen.contains("raised beds"));
    });
}

#[tokio::test]
async fn a_status_message_to_hull_does_not_swallow_the_answer() {
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Garden lead", "Count the beds"),
        text_turn("Asked the Garden lead"),
        text_turn("Noted"),
        text_turn("Noted"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Counter", "Count the beds"),
        text_turn("I've asked the Counter"),
        text_turn("Verified: 2 beds"),
    ]));
    let counter_provider = Arc::new(ScriptedProvider::new(vec![
        notice("status", "hull", "Counting now"),
        text_turn("2 beds"),
    ]));
    let garden = garden_with_counter(
        root.path(),
        hull_provider,
        lead_provider.clone(),
        counter_provider,
    )
    .await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    tell_hull(&garden.runtime, "How many beds?").await;
    wait_for_runs(&mut admitted, garden.lead, 2).await;
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    lead_provider.requests(|requests| {
        let reply = user_texts(std::slice::from_ref(requests[2].messages.last().unwrap()));
        assert!(reply[0].contains("2 beds"), "{reply:?}");
    });
}

/// A second request joins the lead's turn before the lead passes the first on and waits. Both are
/// Hull's, so the lead is asked which one that is by work ID. Each gets its own result, once.
#[tokio::test]
async fn requests_that_share_a_turn_are_each_answered_once() {
    let root = tempfile::tempdir().unwrap();
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (counting, counted) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tell("first", "Garden lead", "Count the beds"),
        tell("second", "Garden lead", "Pull the weeds"),
        text_turn("Asked the lead twice"),
        text_turn("Noted"),
        text_turn("Noted"),
    ]));
    let delegate = |on_behalf_of: Option<&str>| {
        let mut arguments =
            serde_json::json!({"to": "Counter", "text": "Count the beds", "wait_for_reply": true});
        if let Some(named) = on_behalf_of {
            arguments["on_behalf_of"] = named.into();
        }
        tool_turn("delegate", "send_message", arguments)
    };
    let lead_provider = Arc::new(
        ScriptedProvider::new(Vec::new())
            .with_responder(move |call, messages| match call {
                0 => notice("update", "hull", "Counting started"),
                1 => delegate(None),
                2 => {
                    // The refusal lists each request's work ID beside its words.
                    let refused = format!("{:?}", messages.last());
                    assert!(refused.contains("unclear_request"), "{refused}");
                    let before = &refused[..refused.find("Count the beds").unwrap()];
                    delegate(Some(&before[before.rfind("work ").unwrap() + 5..][..36]))
                }
                3 => text_turn("Weeds pulled. The Counter is counting."),
                _ => text_turn("Verified: 2 beds"),
            })
            .with_gate_at_call(0, started.clone(), release.clone()),
    );
    let garden = garden_with_counter(
        root.path(),
        hull_provider.clone(),
        lead_provider.clone(),
        Arc::new(
            ScriptedProvider::new(vec![text_turn("2 beds")])
                .with_gate(counting.clone(), counted.clone()),
        ),
    )
    .await;
    tell_hull(&garden.runtime, "Count the beds and pull the weeds").await;
    started.notified().await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while hull_provider.request_count() < 3 {
            tokio::task::yield_now().await;
        }
        release.notify_one();
        // The weeds do not wait for the count.
        counting.notified().await;
        while !hull_provider.requests(|requests| {
            user_texts(&requests.last().unwrap().messages)
                .join("\n")
                .contains("Weeds pulled")
        }) {
            tokio::task::yield_now().await;
        }
        counted.notify_one();
        while !hull_provider.requests(|requests| {
            let heard = user_texts(&requests.last().unwrap().messages).join("\n");
            heard.contains("Verified: 2 beds") && heard.contains("Weeds pulled")
        }) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Hull should hear both answers");
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    lead_provider.requests(|requests| {
        let first_user_message = |text: &str| {
            requests
                .iter()
                .enumerate()
                .find_map(|(index, request)| {
                    request.messages.iter().find_map(|message| {
                        (message.role() == Role::User
                            && user_texts(std::slice::from_ref(message))
                                .join("\n")
                                .contains(text))
                        .then(|| (index, message.id()))
                    })
                })
                .expect("the lead should receive the request")
        };
        let (count_turn, count_message) = first_user_message("Count the beds");
        let (weeds_turn, weeds_message) = first_user_message("Pull the weeds");
        assert_ne!(count_message, weeds_message, "each task has its own input");
        assert_eq!(count_turn, 0);
        assert!(weeds_turn <= 1, "read no later than the next call");
    });
    hull_provider.requests(|requests| {
        let heard = user_texts(&requests.last().unwrap().messages).join("\n");
        for once in [
            "\"Count the beds\"",
            "\"Pull the weeds\"",
            "Weeds pulled. The Counter is counting.",
            "Verified: 2 beds",
            "Counting started",
        ] {
            assert_eq!(heard.matches(once).count(), 1, "{once}: {heard}");
        }
    });
}

#[tokio::test]
async fn a_progress_update_to_the_requesting_seat_does_not_replace_its_result() {
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Garden lead", "Count the beds"),
        text_turn("Asked the Garden lead"),
        text_turn("Noted"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Counter", "Count the beds"),
        text_turn("I've asked the Counter"),
        text_turn("Verified: 2 beds"),
    ]));
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let counter_provider = Arc::new(
        ScriptedProvider::new(vec![
            notice("status", "Lead", "Counting now"),
            text_turn("2 beds"),
            text_turn("Thanks"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let garden = garden_with_counter(
        root.path(),
        hull_provider.clone(),
        lead_provider.clone(),
        counter_provider,
    )
    .await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    tell_hull(&garden.runtime, "How many beds?").await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        started.notified().await;
        while lead_provider.request_count() < 2 {
            tokio::task::yield_now().await;
        }
        release.notify_one();
        started.notified().await;
        release.notify_one();
    })
    .await
    .expect("counter sends its update and result");
    wait_for_runs(&mut admitted, garden.runtime.hull_seat_id(), 2).await;
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    lead_provider.requests(|requests| {
        let heard = user_texts(&requests.last().unwrap().messages).join("\n");
        assert_eq!(heard.matches("Counting now").count(), 1, "{heard}");
        assert_eq!(heard.matches("2 beds").count(), 1, "{heard}");
    });
    hull_provider.requests(|requests| {
        let reply = user_texts(std::slice::from_ref(requests[2].messages.last().unwrap()));
        assert!(reply[0].contains("Verified: 2 beds"), "{reply:?}");
    });
}

#[tokio::test]
async fn a_status_update_does_not_settle_work_before_delegation() {
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Garden lead", "Count the beds"),
        text_turn("Asked the Garden lead"),
        text_turn("Noted the Garden lead is checking"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        notice("reply", "hull", "I am checking"),
        tell("delegate", "Counter", "Count the beds"),
        text_turn("I delegated the count"),
        text_turn("The Counter found 2 beds"),
    ]));
    let counter_provider = Arc::new(ScriptedProvider::new(vec![text_turn("2 beds")]));
    let garden = garden_with_counter(
        root.path(),
        hull_provider.clone(),
        lead_provider,
        counter_provider,
    )
    .await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    tell_hull(&garden.runtime, "How many beds?").await;
    wait_for_runs(&mut admitted, garden.runtime.hull_seat_id(), 2).await;
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    hull_provider.requests(|requests| {
        assert_eq!(
            requests.len(),
            3,
            "the progress update does not start an acknowledgement turn"
        );
        let reply = user_texts(std::slice::from_ref(requests[2].messages.last().unwrap()));
        assert!(reply[0].contains("The Counter found 2 beds"), "{reply:?}");
        assert!(!reply[0].contains("I am checking"), "{reply:?}");
        let conversation = user_texts(&requests[2].messages).join("\n");
        assert_eq!(
            conversation.matches("I am checking").count(),
            1,
            "{conversation}"
        );
    });
}

#[tokio::test]
async fn a_run_that_sends_a_partial_update_then_fails_reports_the_failure() {
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Garden lead", "Count the beds"),
        text_turn("Asked the Garden lead"),
        text_turn("Noted"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Counter", "Count the beds"),
        text_turn("I've asked the Counter"),
        text_turn("Verified: 2 beds"),
    ]));
    let counter_provider = Arc::new(ScriptedProvider::new(vec![
        notice("reply", "Lead", "2 beds"),
        vec![Err(hull_providers::ProviderError::InvalidRequest)],
    ]));
    let garden = garden_with_counter(
        root.path(),
        hull_provider,
        lead_provider.clone(),
        counter_provider,
    )
    .await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    tell_hull(&garden.runtime, "How many beds?").await;
    wait_for_runs(&mut admitted, garden.runtime.hull_seat_id(), 2).await;
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    lead_provider.requests(|requests| {
        let seen = requests
            .iter()
            .map(|request| user_texts(&request.messages).join("\n"))
            .collect::<String>();
        assert!(
            seen.contains("The work failed before it finished"),
            "{seen}"
        );
    });
}

#[tokio::test]
async fn a_failed_delegation_tells_the_requesting_seat_once() {
    let root = tempfile::tempdir().unwrap();
    let hull_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to": "Garden lead", "text": "Count the beds"}),
        ),
        text_turn("Asked the Garden lead"),
        text_turn("The count failed"),
    ]));
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({"to": "Counter", "text": "Count the beds"}),
        ),
        text_turn("I've asked the Counter"),
        text_turn("The Counter could not count the beds"),
    ]));
    let garden = garden_with_counter(
        root.path(),
        hull_provider.clone(),
        lead_provider.clone(),
        Arc::new(ScriptedProvider::new(vec![
            vec![Err(hull_providers::ProviderError::InvalidRequest)],
            text_turn("Three beds"),
        ])),
    )
    .await;
    let mut admitted = hull_runtime::testing::run_starts(&garden.runtime);
    let mut starts = hull_runtime::testing::run_starts(&garden.runtime);
    tell_hull(&garden.runtime, "How many beds?").await;
    wait_for_runs(&mut admitted, garden.runtime.hull_seat_id(), 2).await;
    let first = std::iter::from_fn(|| starts.try_recv().ok())
        .find(|event| event.project == Some(garden.project) && event.owner != garden.lead)
        .unwrap();
    let failed = garden
        .runtime
        .run_record(first.project, first.run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.state, hull_core::RunState::Failed);
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|reason| !reason.is_empty())
    );
    let task = failed.context.task().unwrap();
    let retry = RunId::new();
    garden
        .runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: first.owner,
            message: Message::from_text(Role::User, "Retry the count"),
            execution: SeatMessageExecution {
                run: retry,
                work: Some((hull_core::Scope::of_project(garden.project), task)),
                route: RouteId::from("extra-route"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let history = store
        .seat_recent_runs(first.project, first.owner, None, 10)
        .unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].run, retry);
    assert_eq!(history[0].state, hull_core::RunState::Completed);
    assert_eq!(history[0].retry_of, Some(first.run));
    assert_eq!(history[0].task, Some(task));
    hull_provider.requests(|requests| {
        let reply = format!("{:?}", requests[2].messages.last().unwrap());
        assert!(
            reply.contains("The Counter could not count the beds"),
            "{reply}"
        );
    });
    lead_provider.requests(|requests| {
        assert_eq!(requests.len(), 3);
        let notice = user_texts(&requests[2].messages).join("\n");
        assert_eq!(
            notice.matches("The work failed before it finished").count(),
            1
        );
        assert!(
            notice.contains(&hull_providers::ProviderError::InvalidRequest.to_string()),
            "{notice}"
        );
    });
}

async fn assert_shared_host_transcript(root: &std::path::Path, project: ProjectId, lead: SeatId) {
    let runtime = Runtime::open_local(root).await.unwrap();
    let runs = runtime
        .seat_transcript_runs(None, runtime.hull_seat_id())
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);
    let mut attributed = 0;
    for run in &runs {
        let page = runtime
            .transcript_page(None, run.run, None, 100, 65536)
            .await
            .unwrap();
        attributed += page
            .blocks
            .iter()
            .filter(|block| block.message.sender_label() == Some("Garden / Lead"))
            .count();
    }
    assert_eq!(
        attributed, 2,
        "Hull receives an attributed update and final reply"
    );
    assert!(
        runs.iter()
            .all(|run| run.task.is_none() && run.user_messages.is_empty())
    );
    let run = runs.last().unwrap().run;
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.context.target, hull_core::RunTarget::Host);
    assert_eq!(record.context.owner, runtime.hull_seat_id());
    assert_eq!(
        runtime
            .latest_run_for_seat(None, runtime.hull_seat_id())
            .await
            .unwrap(),
        Some(runs[0].run)
    );
    let first = runtime
        .transcript_page(None, run, None, 1, 65536)
        .await
        .unwrap();
    assert_eq!(first.project, None);
    assert!(
        first
            .blocks
            .iter()
            .all(|block| block.message.sender_label().is_none())
    );
    assert!(
        first
            .blocks
            .iter()
            .any(|block| block.message.role() == Role::User)
    );
    let cursor = first.next_cursor.unwrap();
    assert_eq!(cursor.project(), None);
    let rest = runtime
        .transcript_page(None, run, Some(cursor), 100, 65536)
        .await
        .unwrap();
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
            .seat_transcript_runs(Some(project), runtime.hull_seat_id())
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
        .transcript_page(Some(project), project_run, None, 100, 65536)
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
                .transcript_page(scope, run, cursor, 100, 65536)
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
async fn identical_replies_arriving_during_a_final_answer_share_the_next_turn() {
    use tokio::sync::Notify;
    let root = tempfile::tempdir().unwrap();
    let drafting = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let answer = Arc::new(Notify::new());
    // The lead has started on the first request, so the second gets its own turn and reply.
    let first_started = Arc::new(Notify::new());
    let hull = Arc::new(
        ScriptedProvider::new(vec![
            tell("first", "Garden lead", "Count red beds"),
            tell("second", "Garden lead", "Count blue beds"),
            text_turn("Asked for both counts"),
            text_turn("Two beds of each colour"),
        ])
        .with_gate_at_call(1, Arc::new(Notify::new()), first_started.clone())
        .with_gate_at_call(2, drafting.clone(), finish.clone()),
    );
    let lead = Arc::new(
        ScriptedProvider::new(vec![text_turn("Two beds"), text_turn("Two beds")])
            .with_gate_at_call(0, first_started, answer.clone()),
    );
    let garden = garden_with_providers(root.path(), hull.clone(), lead).await;
    let runtime = &garden.runtime;
    let seat = runtime.hull_seat_id();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(tell_hull(runtime, "Count by colour"), async {
            drafting.notified().await;
            answer.notify_one();
            while runtime.queued_seat_messages(None, seat).unwrap().len() < 2 {
                tokio::task::yield_now().await;
            }
            finish.notify_one();
        });
    })
    .await
    .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    hull.requests(|requests| {
        assert_eq!(requests.len(), 4);
        let messages = &requests[3].messages;
        let tail = &messages[messages.len() - 3..];
        assert_eq!(tail[0].role(), Role::Assistant);
        assert!(
            matches!(&tail[0].content()[0], ContentBlock::Text{text} if text=="Asked for both counts")
        );
        let replies = user_texts(tail);
        assert_eq!(replies.len(), 2);
        for request in ["Count red beds", "Count blue beds"] {
            assert_eq!(
                replies.iter().filter(|text| text.contains(request)).count(),
                1
            );
        }
        assert!(replies.iter().all(|text| text.contains("Two beds")));
    });
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runs = store.seat_recent_runs(None, seat, None, 10).unwrap();
    assert_eq!(runs.len(), 2, "the finished answer goes out first");
    assert!(store.pending_messages(None).unwrap().is_empty());
}

#[tokio::test]
async fn a_follow_up_is_answered_before_the_report_that_arrives_during_it() {
    use tokio::sync::Notify;
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let task = Arc::new(std::sync::OnceLock::<hull_core::TaskId>::new());
    let checked = task.clone();
    let working = Arc::new(Notify::new());
    let answer = Arc::new(Notify::new());
    let drafting = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let hull = Arc::new(ScriptedProvider::new(vec![]).with_responder(move |call, _| match call {
        0 => tool_turn(
            "assign",
            "send_message",
            serde_json::json!({"to":"Garden lead", "text":"Count beds", "wait_for_reply":true}),
        ),
        1 => tool_turn(
            "check",
            "project.read_task_result",
            serde_json::json!({"project_id":project, "task_id":checked.get().unwrap()}),
        ),
        2 => text_turn("Still counting"),
        _ => text_turn("Garden: two beds"),
    }).with_gate_at_call(2, drafting.clone(), finish.clone()));
    let lead = Arc::new(
        ScriptedProvider::new(vec![text_turn("Two beds")]).with_gate_at_call(
            0,
            working.clone(),
            answer.clone(),
        ),
    );
    let garden = garden_with_project(project, root.path(), hull.clone(), lead).await;
    let runtime = &garden.runtime;
    let seat = runtime.hull_seat_id();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tell_hull(runtime, "Ask the lead to count beds").await;
        working.notified().await;
        let assignments = runtime
            .seat_transcript_runs(Some(project), garden.lead)
            .await
            .unwrap();
        task.set(assignments[0].task.unwrap()).unwrap();
        tokio::join!(tell_hull(runtime, "Include the garden name"), async {
            drafting.notified().await;
            answer.notify_one();
            while runtime.queued_seat_messages(None, seat).unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            finish.notify_one();
        });
        while hull.request_count() < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let runs = store.seat_recent_runs(None, seat, None, 10).unwrap();
    assert_eq!(runs.len(), 3);
    assert!(store.pending_messages(None).unwrap().is_empty());
    let [report, follow_up] =
        [0, 1].map(|run| format!("{:?}", store.transcripts_for_run(runs[run].run).unwrap()));
    assert!(follow_up.contains("Still counting") && !follow_up.contains("Two beds"));
    assert!(report.contains("Two beds") && report.contains("Garden: two beds"));
}

#[tokio::test]
async fn asking_seat_withdraws_its_open_question_with_a_reason() {
    use hull_runtime::{DecisionInboxFilter, DecisionReadContext};
    let root = tempfile::tempdir().unwrap();
    let decision = Arc::new(std::sync::Mutex::new(String::new()));
    let seen = decision.clone();
    let provider = Arc::new(ScriptedProvider::new(Vec::new()).with_responder(
        move |call, _| {
            let id = seen.lock().unwrap().clone();
            match call {
                0 => tool_turn(
                    "ask",
                    "project.ask_user",
                    serde_json::json!({"question": "Ship it?", "options": ["Yes", "No"]}),
                ),
                1 => tool_turn(
                    "withdraw",
                    "withdraw_question",
                    serde_json::json!({"decision_id": id, "reason": "Settled in the issue thread."}),
                ),
                2 => text_turn("Withdrawn"),
                3 => tool_turn(
                    "withdraw-again",
                    "withdraw_question",
                    serde_json::json!({"decision_id": id, "reason": "Again."}),
                ),
                _ => text_turn("Refused"),
            }
        },
    ));
    let runtime = host_question_runtime(root.path(), provider, "withdraw-question").await;
    let (ask_run, withdraw_run, again_run) = (RunId::new(), RunId::new(), RunId::new());
    crate::tell_seat(
        &runtime,
        SeatId::HULL_LEAD,
        "withdraw-question",
        ask_run,
        "Ask",
    )
    .await;
    let context = DecisionReadContext::for_local_user_including_host(Vec::new());
    let waiting = runtime
        .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
        .await
        .unwrap();
    let id = waiting.decisions[0].request.id;
    *decision.lock().unwrap() = id.to_string();

    crate::tell_seat(
        &runtime,
        SeatId::HULL_LEAD,
        "withdraw-question",
        withdraw_run,
        "Settled",
    )
    .await;
    assert!(
        runtime
            .decision_inbox_page(&context, DecisionInboxFilter::WaitingOnYou, None, 10)
            .await
            .unwrap()
            .decisions
            .is_empty()
    );
    let history = runtime
        .decision_history_page(&context, None, id, None)
        .await
        .unwrap();
    let withdrawn = history.items.last().unwrap();
    assert_eq!(withdrawn.kind, hull_core::DecisionActivityKind::Cancelled);
    assert_eq!(
        withdrawn.reason.as_deref(),
        Some("Settled in the issue thread.")
    );

    crate::tell_seat(
        &runtime,
        SeatId::HULL_LEAD,
        "withdraw-question",
        again_run,
        "Again",
    )
    .await;
    let transcript = runtime
        .transcript_page(None, again_run, None, 100, 65536)
        .await
        .unwrap();
    assert!(
        transcript
            .blocks
            .iter()
            .flat_map(|record| record.message.content())
            .any(|block| matches!(
                block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(),
                    hull_core::ToolOutcome::Error { code, .. } if code == "not_open")
            ))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn urgent_notice_continues_existing_work_once_without_a_delivery_task() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let lead = Arc::new(
        ScriptedProvider::new(vec![text_turn("obsolete"), text_turn("Stopped safely")])
            .with_gate_at_call(0, started.clone(), Arc::new(tokio::sync::Notify::new())),
    );
    let hull = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "urgent",
            "send_message",
            serde_json::json!({
                "to": "Garden lead", "text": "Stop the old edit immediately",
                "no_reply": true, "requires_work": false, "interrupt": true
            }),
        ),
        text_turn("Update sent"),
    ]));
    let garden = garden_with_providers(root.path(), hull.clone(), lead.clone()).await;
    let task = TaskId::new();
    garden
        .runtime
        .create_task(garden.project, task, "Edit".into(), garden.lead)
        .await
        .unwrap();
    let run = RunId::new();
    let delivery = garden
        .runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: garden.lead,
            message: Message::from_text(Role::User, "Edit the beds"),
            execution: SeatMessageExecution {
                run,
                work: Some((hull_core::Scope::of_project(garden.project), task)),
                route: RouteId::from("lead-route"),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    tell_hull(&garden.runtime, "Send the urgent update").await;
    assert!(delivery.wait_for_completion().await.is_err());
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while lead.request_count() < 2 || !garden.runtime.working_seats().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("urgent continuation finishes");
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    lead.requests(|requests| {
        assert_eq!(requests.len(), 2);
        let text = user_texts(&requests[1].messages).join("\n");
        assert_eq!(
            text.matches("Stop the old edit immediately").count(),
            1,
            "{text}"
        );
    });
    let db = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let tasks: i64 = db
        .query_row(
            "SELECT count(*) FROM tasks WHERE owner=?1",
            [garden.lead.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tasks, 1);
    let runs: Vec<String> = {
        let mut statement = db
            .prepare("SELECT task_id FROM runs WHERE seat_id=?1 ORDER BY rowid")
            .unwrap();
        let rows = statement
            .query_map([garden.lead.to_string()], |row| row.get(0))
            .unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(runs, vec![task.to_string(), task.to_string()]);
    let notices: i64 = db.query_row("SELECT count(*) FROM transcripts t JOIN runs r ON r.id=t.run_id WHERE r.seat_id=?1 AND t.message_json LIKE '%Stop the old edit immediately%'", [garden.lead.to_string()], |row| row.get(0)).unwrap();
    assert_eq!(notices, 1);
    assert_eq!(
        hull.request_count(),
        2,
        "notice must not trigger an acknowledgement"
    );
}

#[tokio::test]
async fn fresh_assignment_to_requester_is_not_mistaken_for_progress() {
    let root = tempfile::tempdir().unwrap();
    let hull = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Garden lead", "Count beds"),
        text_turn("Delegated"),
        text_turn("Noted"),
        text_turn("Noted"),
    ]));
    let lead = Arc::new(ScriptedProvider::new(vec![
        tell("delegate", "Counter", "Count beds"),
        text_turn("Counting delegated"),
        text_turn("Soil inspected"),
        text_turn("All done"),
        text_turn("All done"),
    ]));
    let counter = Arc::new(ScriptedProvider::new(vec![
        tell("fresh", "Lead", "Please inspect the soil"),
        text_turn("Two beds counted"),
        text_turn("Soil result noted"),
        text_turn("Done"),
    ]));
    let garden = garden_with_counter(root.path(), hull, lead, counter).await;
    tell_hull(&garden.runtime, "Count beds").await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let db = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
            let found: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE owner=?1 AND outcome='Please inspect the soil')", [garden.lead.to_string()], |row| row.get(0)).unwrap();
            if found { break; }
            tokio::task::yield_now().await;
        }
    }).await.expect("fresh assignment to requester creates work");
    garden.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let db = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    let count: i64 = db.query_row("SELECT count(*) FROM tasks WHERE owner=?1 AND outcome='Please inspect the soil' AND requester_seat IS NOT NULL", [garden.lead.to_string()], |row| row.get(0)).unwrap();
    assert_eq!(count, 1);
}
