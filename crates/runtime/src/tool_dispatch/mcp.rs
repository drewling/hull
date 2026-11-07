use super::{
    Arc, AtomicBool, AttemptId, CancellationToken, CommandId, ContentHash, EffectBroker, EffectId,
    Future, InvocationError, McpCall, McpError, McpSession, Ordering, Pin, ProviderError,
    RunContext, Runtime, RuntimeError, Timestamp, ToolCall, ToolCallNoDispatchOutcome, ToolOutcome,
};

impl Runtime {
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Scope validation, durable dispatch admission, and uncertain-result mapping form one broker state machine."
    )]
    pub(super) async fn invoke_mcp_tool(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        effect: EffectId,
        arguments_hash: ContentHash,
        schema_hash: &ContentHash,
        catalog_revision: &ContentHash,
        session: &McpSession,
        cancellation: CancellationToken,
        dispatch_started: impl FnOnce() -> Option<super::super::tool_activity::ToolActivityGuard> + Send,
    ) -> Result<ToolOutcome, RuntimeError> {
        const MCP_CALL_TIMEOUT: i64 = 30;
        let request = McpCall::new(
            context.clone(),
            effect,
            call.clone(),
            catalog_revision.clone(),
            schema_hash.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(MCP_CALL_TIMEOUT)),
        );
        let expected_context = context.clone();
        let expected_call = call.clone();
        let expected_schema = schema_hash.clone();
        let expected_catalog = catalog_revision.clone();
        let intent_attempted = Arc::new(AtomicBool::new(false));
        let dispatch_attempted = Arc::new(AtomicBool::new(false));
        let intent_attempted_for_callback = intent_attempted.clone();
        let dispatch_attempted_for_callback = dispatch_attempted.clone();
        let runtime = self.clone();
        let cancellation_for_callback = cancellation.clone();
        let session_project = session.key().project();
        let broker: &EffectBroker = &move |request: &McpCall| -> Pin<
            Box<dyn Future<Output = Result<(), McpError>> + Send + '_>,
        > {
            let request = request.clone();
            let runtime = runtime.clone();
            let expected_context = expected_context.clone();
            let expected_call = expected_call.clone();
            let expected_schema = expected_schema.clone();
            let expected_catalog = expected_catalog.clone();
            let intent_attempted = intent_attempted_for_callback.clone();
            let dispatch_attempted = dispatch_attempted_for_callback.clone();
            let cancellation = cancellation_for_callback.clone();
            let arguments_hash = arguments_hash.clone();
            Box::pin(async move {
                if request.context != expected_context
                    || request.effect_id != effect
                    || request.call != expected_call
                    || request.schema_hash != expected_schema
                    || request.catalog_revision != expected_catalog
                    || request.context.scope.project() != session_project
                {
                    return Err(McpError::Broker("Runtime scope validation failed".into()));
                }
                let run = request.context.run;
                let fence = request.context.owner;
                let call_id = request.call.id();
                let tool_name = request.call.name().to_owned();
                intent_attempted.store(true, Ordering::Release);
                runtime
                    .store_call(move |store| {
                        store.record_effect_intent(
                            CommandId::new(),
                            run,
                            attempt,
                            effect,
                            call_id,
                            &tool_name,
                            arguments_hash,
                            fence,
                        )
                    })
                    .await
                    .map_err(|_| McpError::Broker("Runtime could not record tool intent".into()))?;
                if cancellation.is_cancelled() {
                    return Err(McpError::Broker(
                        "Runtime cancellation prevented dispatch".into(),
                    ));
                }
                dispatch_attempted.store(true, Ordering::Release);
                let admission = runtime
                    .store_call(move |store| {
                        store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
                        store.mark_effect_dispatched(CommandId::new(), effect, fence)
                    })
                    .await;
                if admission.is_err() {
                    runtime.inner.tool_activity.publish_call_event(
                        run,
                        attempt,
                        call_id,
                        Some(effect),
                        super::super::tool_activity::ToolCallActivityStage::AdmissionUncertain,
                    );
                    return Err(McpError::Broker(
                        "Runtime dispatch admission is uncertain".into(),
                    ));
                }
                runtime.inner.tool_activity.publish_call_event(
                    run,
                    attempt,
                    call_id,
                    Some(effect),
                    super::super::tool_activity::ToolCallActivityStage::DispatchAdmitted,
                );
                Ok(())
            })
        };

        match session
            .invoke_with_dispatch_hook(&request, broker, &cancellation, dispatch_started)
            .await
        {
            Ok(result) => Ok(result.outcome().clone()),
            Err(InvocationError::Uncertain { .. }) => Ok(ToolOutcome::Unknown {
                reason: "MCP dispatch outcome is uncertain; the call will not be replayed".into(),
            }),
            Err(InvocationError::BeforeDispatch(
                McpError::CancelledBeforeDispatch | McpError::Closed,
            )) if !intent_attempted.load(Ordering::Acquire) => {
                self.record_tool_call_not_dispatched(
                    context,
                    attempt,
                    call,
                    ToolCallNoDispatchOutcome::Cancelled,
                )
                .await?;
                Err(RuntimeError::Provider(ProviderError::Cancelled))
            }
            Err(InvocationError::BeforeDispatch(
                McpError::CancelledBeforeDispatch | McpError::Closed,
            )) => Err(RuntimeError::EffectOutcomeUncertain),
            Err(InvocationError::BeforeDispatch(_))
                if dispatch_attempted.load(Ordering::Acquire) =>
            {
                Ok(ToolOutcome::Unknown {
                    reason: "MCP dispatch admission is uncertain; the call will not be replayed"
                        .into(),
                })
            }
            Err(InvocationError::BeforeDispatch(_)) if intent_attempted.load(Ordering::Acquire) => {
                Err(RuntimeError::EffectOutcomeUncertain)
            }
            Err(InvocationError::BeforeDispatch(_)) => {
                self.record_tool_call_not_dispatched(
                    context,
                    attempt,
                    call,
                    ToolCallNoDispatchOutcome::Error,
                )
                .await?;
                Err(RuntimeError::McpCallRejected)
            }
        }
    }
}
