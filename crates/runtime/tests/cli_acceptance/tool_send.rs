use super::*;

struct ToolSendProvider(AtomicUsize);

impl Provider for ToolSendProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call_number = self.0.fetch_add(1, Ordering::SeqCst);
        let has_list_tool = request
            .tools()
            .iter()
            .any(|schema| schema.name == "project.list_dir");
        let saw_successful_tool_result = request.messages().iter().any(|message| {
            message.content().iter().any(|block| match block {
                ContentBlock::ToolResult(result) => matches!(
                    result.outcome(),
                    hull_core::ToolOutcome::Success { content }
                        if content.iter().any(|block| matches!(
                            block,
                            ContentBlock::Text { text } if text.contains("Cargo.toml")
                        ))
                ),
                _ => false,
            })
        });
        Box::pin(async move {
            if call_number == 0 {
                assert!(
                    has_list_tool,
                    "plain sends expose the registered project list tool"
                );
                let provider_call_id = ProviderCallId::new("plain-send-list-dir").unwrap();
                let arguments = serde_json::json!({"path": "."});
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.list_dir".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.list_dir".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            } else {
                assert!(
                    saw_successful_tool_result,
                    "the final provider turn receives the successful directory listing"
                );
                Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta("directory listed".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

fn tool_send_route() -> Route {
    Route::new(
        RouteId::from("cli-tool-send-route"),
        ProviderId::from("cli-tool-send-provider"),
        "https://example.invalid",
        "cli-tool-send-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    )
}

#[tokio::test]
async fn plain_seat_send_completes_a_project_tool_call() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(
        project_root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\n",
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let provider = Arc::new(ToolSendProvider(AtomicUsize::new(0)));
    let runtime = Runtime::new_with_tools(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![tool_send_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-tool-send-provider"),
            name: "CLI tool-send provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_list_dir(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Plain send tool call".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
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

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let command = parse_args(&[
        "seat".into(),
        seat_argument,
        "send".into(),
        "--route".into(),
        "cli-tool-send-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "List the project directory".into(),
        "--json".into(),
    ])
    .unwrap();
    let result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &command.command,
    )
    .await
    .unwrap();

    assert_eq!(result["completed"], true);
    assert_eq!(provider.0.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
