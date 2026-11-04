//! The ordinary CLI `/compact` command stays on its normal compaction path.

use super::*;

struct CompactProvider(Arc<AtomicUsize>);

impl Provider for CompactProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn count_input_tokens(
        &self,
        _: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                Err(ProviderError::Cancelled)
            } else {
                Ok(1)
            }
        })
    }

    fn stream(
        &self,
        _: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.0.clone();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta(
                    "Objective: retain the decision and next action.".into(),
                )),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn compact_runtime(root: &Path, calls: &Arc<AtomicUsize>) -> Runtime {
    write_compact_route_config(root);
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI compact test provider".into(),
            adapter: Arc::new(CompactProvider(calls.clone())),
        }],
    )
    .unwrap()
}

fn write_compact_route_config(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("provider-routes.json"),
        br#"{"default_route":"cli-test-route","routes":[{"id":"cli-test-route","provider_id":"cli-test-provider","provider":"openai","endpoint":"https://example.invalid/v1","model":"cli-test-model","auth":"api_key"}]}"#,
    )
    .unwrap();
}

async fn send(
    runtime: &Runtime,
    project: ProjectId,
    root: &Path,
    seat: SeatId,
    message: &str,
    with_route_source: bool,
) -> Result<serde_json::Value, String> {
    let mut arguments = vec!["seat".to_owned(), seat.to_string(), "send".to_owned()];
    if with_route_source {
        arguments.extend([
            "--route".to_owned(),
            "cli-test-route".to_owned(),
            "--source".to_owned(),
            "Cargo.toml".to_owned(),
        ]);
    }
    arguments.push(message.to_owned());
    arguments.push("--json".to_owned());
    let request = parse_args(&arguments).map_err(|error| error.to_string())?;
    cli::execute(runtime, project, &root.join("artifacts"), &request.command)
        .await
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn cli_compact_runs_the_normal_compaction_command() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = compact_runtime(&data_dir, &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Compact CLI acceptance".into(),
            root: Some(directory.path().to_path_buf()),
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

    send(
        &runtime,
        project,
        &data_dir,
        seat,
        "Record the decision and next action.",
        true,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let compacted = send(
        &runtime,
        project,
        &data_dir,
        seat,
        "/compact Keep the exact decision and next action.",
        false,
    )
    .await
    .unwrap();
    assert!(compacted["compacted"].as_bool().unwrap());
    assert!(compacted["command_id"].as_str().is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
