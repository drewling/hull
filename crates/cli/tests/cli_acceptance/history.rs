use super::*;
use hull_runtime::testing::{ScriptedProvider, text_turn};

#[tokio::test]
async fn successive_queue_less_cli_sends_include_prior_chat_turns() {
    let directory = TempDir::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("remembered answer")]));
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI history test provider".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "History test".into(),
            root: std::env::temp_dir(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let seat_arg = seat.to_string();
    for text in ["first remembered question", "second question"] {
        let request = parse_args(&[
            "seat".into(),
            seat_arg.clone(),
            "send".into(),
            "--route".into(),
            "cli-test-route".into(),
            "--source".into(),
            "Cargo.toml".into(),
            text.into(),
            "--json".into(),
        ])
        .unwrap();
        cli::execute(
            &runtime,
            project,
            &directory.path().join("artifacts"),
            &request.command,
        )
        .await
        .unwrap();
    }

    assert_eq!(provider.request_count(), 2);
    let second = provider.requests(|requests| requests[1].messages.clone());
    let texts = second
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| {
            if let ContentBlock::Text { text } = block {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let first_prompt = texts
        .iter()
        .position(|text| text.contains("first remembered question"))
        .unwrap();
    let prior_answer = texts
        .iter()
        .position(|text| text.contains("remembered answer"))
        .unwrap();
    let current_prompt = texts
        .iter()
        .position(|text| text.contains("second question"))
        .unwrap();
    assert!(first_prompt < prior_answer && prior_answer < current_prompt);
}
