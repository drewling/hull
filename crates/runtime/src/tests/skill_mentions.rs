use super::*;

const MESSAGE: &str = "Please run /release-notes for the alpha";
const LEADING: &str = "/release-notes for the alpha";

fn skill_result(request: &RecordedRequest) -> Option<String> {
    request
        .messages
        .iter()
        .flat_map(Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => match result.outcome() {
                ToolOutcome::Success { content } => match content.as_slice() {
                    [ContentBlock::Text { text }] => Some(text.clone()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
}

fn system_text(request: &RecordedRequest) -> String {
    request
        .messages
        .iter()
        .filter(|message| message.role() == Role::System)
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn inline_skill_mentions_load_in_hull_chat_and_seat_turns() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let skill_dir = home.join(".agents/skills/release-notes");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: release-notes\ndescription: Draft release notes.\n---\nSKILL-BODY-MARKER",
    )
    .unwrap();
    let load = || {
        tool_turn(
            "load",
            "skill",
            serde_json::json!({"name": "/release-notes"}),
        )
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        load(),
        text_turn("chat done"),
        load(),
        text_turn("seat done"),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        vec![ToolRegistration::skill(&home)],
    )
    .await;

    let hull = runtime
        .send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: MESSAGE.into(),
                    }],
                ),
                execution: crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(64),
                },
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    hull.admitted.await.unwrap().unwrap();
    hull.completion.await.unwrap().unwrap();

    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        MESSAGE,
        Some(64),
    )
    .await
    .unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        for first in [0, 2] {
            assert!(system_text(&requests[first]).contains("release-notes"));
            let loaded = skill_result(&requests[first + 1]).expect("skill result");
            assert!(loaded.contains("SKILL-BODY-MARKER"), "{loaded}");
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn leading_skill_invocation_keeps_the_typed_message_and_loads_the_skill_once() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let skill_dir = home.join(".agents/skills/release-notes");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: release-notes\ndescription: Draft release notes.\n---\nSKILL-BODY-MARKER",
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("chat done")]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        vec![ToolRegistration::skill(&home)],
    )
    .await;
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: LEADING.into(),
        }],
    );
    let id = message.id();
    runtime
        .send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message,
                execution: crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(64),
                },
            },
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    provider.requests(|requests| {
        let user = requests[0]
            .messages
            .iter()
            .find(|message| message.id() == id)
            .expect("typed message reaches the model");
        assert_eq!(
            user.content(),
            [ContentBlock::Text {
                text: LEADING.into()
            }]
        );
        assert!(!system_text(&requests[0]).contains("SKILL-BODY-MARKER"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
