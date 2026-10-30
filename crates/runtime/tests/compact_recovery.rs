//! Caller-level explicit compact retry coverage through the CLI facade.

use super::*;

struct CompactProvider {
    calls: Arc<AtomicUsize>,
    fail_on_call: Option<usize>,
}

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
        let calls = self.calls.clone();
        let fail_on_call = self.fail_on_call;
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if fail_on_call == Some(call) {
                return Ok(Box::pin(stream::iter([
                    Ok(ProviderEvent::TextDelta(
                        "Partial summary before the stream was interrupted.".into(),
                    )),
                    Err(ProviderError::Transient),
                ])) as ProviderStream);
            }
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta(
                    "Objective: keep the project decisions and next action.".into(),
                )),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

fn compact_runtime(root: &Path, calls: &Arc<AtomicUsize>) -> Runtime {
    compact_runtime_with_failure(root, calls, None)
}

fn compact_runtime_with_failure(
    root: &Path,
    calls: &Arc<AtomicUsize>,
    fail_on_call: Option<usize>,
) -> Runtime {
    Runtime::new(
        Store::open(root.join("hull.sqlite")).unwrap(),
        root.join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "CLI compact test provider".into(),
            adapter: Arc::new(CompactProvider {
                calls: calls.clone(),
                fail_on_call,
            }),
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
#[allow(clippy::too_many_lines)]
async fn explicit_compact_retry_reuses_saved_identity_after_runtime_restart() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    write_compact_route_config(&data_dir);
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = compact_runtime(&data_dir, &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Compact retry acceptance".into(),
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
    let now = hull_core::Timestamp::now();
    let owner_holder = "compact-recovery-acceptance".to_owned();
    let owner_lease = runtime
        .acquire_owner(
            project,
            seat,
            owner_holder.clone(),
            hull_core::Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();

    let first = send(
        &runtime,
        project,
        &data_dir,
        seat,
        "/compact Keep the exact decision and next action.",
        false,
    )
    .await
    .unwrap();
    let first_command = first["command_id"].as_str().unwrap().to_owned();
    assert!(first["compacted"].as_bool().unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let request_dir = data_dir
        .join("artifacts/seats")
        .join(project.to_string())
        .join(seat.to_string())
        .join("compact-requests");
    let artifact = fs::read_dir(&request_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&first_command))
        })
        .unwrap();
    let saved_request: serde_json::Value =
        serde_json::from_slice(&fs::read(&artifact).unwrap()).unwrap();
    assert_eq!(
        saved_request["command_id"].as_str(),
        Some(first_command.as_str())
    );
    assert_eq!(
        saved_request["what_to_keep"].as_str(),
        Some("Keep the exact decision and next action.")
    );
    runtime
        .release_owner(project, owner_lease.fence, owner_holder)
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = compact_runtime(&data_dir, &calls);
    let saved = send(&reopened, project, &data_dir, seat, "/compact-saved", false)
        .await
        .unwrap();
    assert!(
        saved["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| { command.as_str() == Some(first_command.as_str()) })
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2, "discovery is read-only");

    let replay = send(
        &reopened,
        project,
        &data_dir,
        seat,
        &format!("/compact-retry {first_command}"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(replay["command_id"], first_command);
    assert!(replay["compacted"].as_bool().unwrap());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "receipt replay must not dispatch again"
    );

    let unknown_command = CommandId::new();
    let error = send(
        &reopened,
        project,
        &data_dir,
        seat,
        &format!("/compact-retry {unknown_command}"),
        false,
    )
    .await
    .unwrap_err();
    assert!(error.contains("stored conversation checkpoint could not be verified"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "unknown identity must not dispatch"
    );

    send(
        &reopened,
        project,
        &data_dir,
        seat,
        "Record the next completed action.",
        true,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    let now = hull_core::Timestamp::now();
    let _reopened_owner_lease = reopened
        .acquire_owner(
            project,
            seat,
            "compact-recovery-acceptance-reopened".into(),
            hull_core::Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();

    let second = send(
        &reopened,
        project,
        &data_dir,
        seat,
        "/compact Start a new compact command.",
        false,
    )
    .await
    .unwrap();
    assert_ne!(second["command_id"].as_str(), Some(first_command.as_str()));
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    fs::write(artifact, b"corrupted saved request").unwrap();
    let error = send(
        &reopened,
        project,
        &data_dir,
        seat,
        &format!("/compact-retry {first_command}"),
        false,
    )
    .await
    .unwrap_err();
    assert!(error.contains("stored conversation checkpoint could not be verified"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "corrupt recovery must fail closed"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn compact_retry_warns_when_no_receipt_does_not_prove_no_provider_call() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    write_compact_route_config(&data_dir);
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = compact_runtime_with_failure(&data_dir, &calls, Some(2));
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Uncertain compact retry".into(),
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

    let now = hull_core::Timestamp::now();
    let owner_holder = "uncertain-compact-retry".to_owned();
    let owner_lease = runtime
        .acquire_owner(
            project,
            seat,
            owner_holder.clone(),
            hull_core::Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let error = send(
        &runtime,
        project,
        &data_dir,
        seat,
        "/compact Keep the exact decision and next action.",
        false,
    )
    .await
    .unwrap_err();
    assert!(error.contains("No receipt does not prove the provider was not called"));
    assert!(error.contains("may make another provider call and incur another charge"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let context = hull_runtime::DecisionReadContext::for_local_user(vec![project]).unwrap();
    let saved = runtime
        .saved_compact_requests(&context, project, seat, None)
        .await
        .unwrap();
    let command = saved.commands.first().copied().unwrap();
    let replay = send(
        &runtime,
        project,
        &data_dir,
        seat,
        &format!("/compact-retry {command}"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(replay["command_id"], command.to_string());
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    runtime
        .release_owner(project, owner_lease.fence, owner_holder)
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
