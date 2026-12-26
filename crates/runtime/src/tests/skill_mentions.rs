use super::*;

const MESSAGE: &str = "Please run /release-notes for the alpha";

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
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    std::fs::write(root.path().join("notes.txt"), "READ-MARKER").unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("chat done"),
        tool_turn(
            "read",
            "project.read_file",
            serde_json::json!({"path":"notes.txt"}),
        ),
        text_turn("seat done"),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        vec![
            ToolRegistration::skill(&home),
            ToolRegistration::project_file_read(project),
        ],
    )
    .await;

    let hull = runtime
        .send_to_seat(crate::DeliverSeatMessageInput {
            steer_busy: false,
            seat: runtime.hull_seat_id(),
            message: Message::from_text(Role::User, MESSAGE),
            execution: crate::SeatMessageExecution {
                run: RunId::new(),
                work: None,
                max_output_tokens: Some(64),
            },
        })
        .await
        .unwrap();
    hull.admitted.await.unwrap().unwrap();
    hull.completion.await.unwrap().unwrap();

    runtime
        .create_project(project, "fixture".into(), root.path().to_owned())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_task(project, task, "generate".into(), seat)
        .await
        .unwrap();
    let artifact = runtime
        .write_file_attachment(b"attachment".to_vec())
        .await
        .unwrap();
    let prompt = Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: MESSAGE.into(),
            },
            ContentBlock::File {
                artifact,
                name: "alpha.txt".into(),
            },
        ],
    );
    let result = runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(project), task)),
                max_output_tokens: Some(64),
            },
            RouteId::from("scripted-route"),
            vec![prompt.clone()],
            None,
        )
        .await;
    assert!(result.is_ok(), "{result:?}");

    provider.requests(|requests| {
        assert_eq!(requests.len(), 3);
        assert!(requests[1].messages.contains(&prompt));
        assert!(
            requests[1]
                .tools
                .iter()
                .any(|tool| tool.name == "project.read_file")
        );
        assert!(
            requests[2]
                .tools
                .iter()
                .any(|tool| tool.name == "project.read_file")
        );
        let read = requests[2]
            .messages
            .iter()
            .flat_map(Message::content)
            .find_map(|block| {
                let ContentBlock::ToolResult(result) = block else {
                    return None;
                };
                let ToolOutcome::Success { content } = result.outcome() else {
                    return None;
                };
                content.iter().find_map(|item| match item {
                    ContentBlock::Text { text } if text.contains("READ-MARKER") => Some(text),
                    _ => None,
                })
            });
        assert!(read.is_some(), "the next request includes the file read");

        for request in requests {
            assert!(system_text(request).contains("release-notes"));
            let loaded =
                skill_result(request).expect("requested skill loaded before the first model call");
            assert!(loaded.contains("SKILL-BODY-MARKER"), "{loaded}");
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn disabled_inline_skill_uses_the_model_turn_without_loading_it() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let skill_dir = home.join(".agents/skills/private");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: private\ndescription: Private instructions.\ndisable-model-invocation: true\n---\nPRIVATE-SKILL-BODY",
    )
    .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("done")]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        vec![ToolRegistration::skill(&home)],
    )
    .await;

    let hull = runtime
        .send_to_seat(crate::DeliverSeatMessageInput {
            steer_busy: false,
            seat: runtime.hull_seat_id(),
            message: Message::from_text(Role::User, "Please run /private"),
            execution: crate::SeatMessageExecution {
                run: RunId::new(),
                work: None,
                max_output_tokens: Some(64),
            },
        })
        .await
        .unwrap();
    hull.admitted.await.unwrap().unwrap();
    hull.completion.await.unwrap().unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 1);
        assert!(skill_result(&requests[0]).is_none());
        assert!(!requests[0]
            .messages
            .iter()
            .flat_map(Message::content)
            .any(|block| matches!(block, ContentBlock::Text { text } if text.contains("PRIVATE-SKILL-BODY"))));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn output_limit_after_auto_skill_recovers_without_running_partial_call() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let skill_dir = home.join(".agents/skills/release-notes");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: release-notes\ndescription: Draft release notes.\n---\nSKILL-BODY-MARKER",
    )
    .unwrap();
    let mut cut_off = tool_turn(
        "partial",
        "skill",
        serde_json::json!({"name": "release-notes"}),
    );
    cut_off.truncate(1);
    cut_off.extend([
        Ok(ProviderEvent::ToolCallArgumentsDelta {
            index: 0,
            fragment: "{\"name\":".into(),
        }),
        Err(ProviderError::MaxTokens {
            max_output_tokens: 64,
        }),
    ]);
    let provider = Arc::new(ScriptedProvider::new(vec![
        cut_off,
        text_turn("Skill loaded; work remains."),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        vec![ToolRegistration::skill(&home)],
    )
    .await;
    let run = RunId::new();
    let hull = runtime
        .send_to_seat(crate::DeliverSeatMessageInput {
            steer_busy: false,
            seat: runtime.hull_seat_id(),
            message: Message::from_text(Role::User, MESSAGE),
            execution: crate::SeatMessageExecution {
                run,
                work: None,
                max_output_tokens: Some(64),
            },
        })
        .await
        .unwrap();
    hull.admitted.await.unwrap().unwrap();
    hull.completion.await.unwrap().unwrap();
    provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        assert!(
            skill_result(&requests[1])
                .unwrap()
                .contains("SKILL-BODY-MARKER")
        );
        assert!(requests[1].tools.is_empty());
    });
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert_eq!(
        transcript
            .iter()
            .flat_map(Message::content)
            .filter(|block| matches!(block, ContentBlock::ToolResult(_)))
            .count(),
        1
    );
    assert!(transcript.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::Text { text } if text == "Skill loaded; work remains.")));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

/// A seat asked "u good" reported ten-day-old work as its current state.
#[tokio::test]
async fn a_chat_resumed_days_later_is_told_how_old_its_history_is() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("The build is failing."),
        text_turn("still here"),
        text_turn("yes"),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        Vec::new(),
    )
    .await;
    let ask = async |text: &str| {
        let turn = runtime
            .send_to_seat(crate::DeliverSeatMessageInput {
                steer_busy: false,
                seat: runtime.hull_seat_id(),
                message: Message::from_text(Role::User, text),
                execution: crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    max_output_tokens: Some(64),
                },
            })
            .await
            .unwrap();
        turn.admitted.await.unwrap().unwrap();
        turn.completion.await.unwrap().unwrap();
    };
    ask("check the build").await;
    rusqlite::Connection::open(root.path().join("store.sqlite"))
        .unwrap()
        .execute("UPDATE runs SET ended_at='2026-01-01T12:00:00Z'", [])
        .unwrap();
    ask("u good").await;
    ask("sure?").await;

    provider.requests(|requests| {
        let notes = |index: usize| {
            requests[index]
                .messages
                .iter()
                .filter(|message| format!("{:?}", message.content()).contains("Note from Hull"))
                .count()
        };
        assert_eq!([notes(0), notes(1), notes(2)], [0, 1, 0]);
    });
}
