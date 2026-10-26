use super::*;
use futures_util::stream;
use hull_core::{ContentBlock, Message, ProviderCallId, ToolOutcome};
use hull_providers::{
    Capability, CapabilityAvailability, Provider, ProviderError, ProviderEvent, ProviderFuture,
    ProviderRequest, ProviderStream,
};
use std::sync::atomic::{AtomicUsize, Ordering};

struct MissingRootWriteProvider {
    calls: AtomicUsize,
    saw_invalid_path: Arc<AtomicBool>,
}

impl Provider for MissingRootWriteProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        if invocation > 0 {
            self.saw_invalid_path.store(
                request
                    .messages()
                    .iter()
                    .flat_map(Message::content)
                    .any(|block| {
                        matches!(block, ContentBlock::ToolResult(result)
                            if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_path"))
                    }),
                Ordering::SeqCst,
            );
            return Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }

        let call_id =
            ProviderCallId::new("missing-root-write").map_err(|_| ProviderError::Transient);
        Box::pin(async move {
            let call_id = call_id?;
            let arguments = serde_json::json!({
                "path": "notes.txt",
                "content": "must not be written",
                "expected_hash": null
            });
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: call_id.clone(),
                    name: "project.write_file".into(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id: call_id,
                    name: "project.write_file".into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn project_write_with_missing_root_returns_invalid_path() {
    let root = tempfile::tempdir().unwrap();
    let missing_project_root = root.path().join("missing-project");
    let saw_invalid_path = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(MissingRootWriteProvider {
            calls: AtomicUsize::new(0),
            saw_invalid_path: saw_invalid_path.clone(),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            missing_project_root.clone(),
        )],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "write notes.txt",
            Some(64),
        ))
        .await
        .unwrap();

    assert!(saw_invalid_path.load(Ordering::SeqCst));
    assert!(!missing_project_root.exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
