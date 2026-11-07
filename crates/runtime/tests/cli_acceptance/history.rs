use super::*;

struct HistoryProvider(Arc<Mutex<Vec<Vec<Message>>>>);

impl Provider for HistoryProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.lock().unwrap().push(request.messages().to_vec());
        Box::pin(async {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("remembered answer".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn successive_queue_less_cli_sends_include_prior_chat_turns() {
    let directory = TempDir::new().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI history test provider".into(),
            adapter: Arc::new(HistoryProvider(requests.clone())),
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
            root: None,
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
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Automatic,
        )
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

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let second = &requests[1];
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
