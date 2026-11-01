use super::{
    Arc, Client, ContentHash, Duration, HashMap, Mutex, Path, REQUEST_DEADLINE, SearchProvider,
    TOOL_SCHEMA, ToolSchema, Value, WebSearchTool, load_providers,
};

impl WebSearchTool {
    pub(super) fn from_data_dir(data_dir: &Path) -> Self {
        let (providers, configuration_error) = load_providers(data_dir);
        Self::with_providers(providers, configuration_error)
    }

    pub(super) fn with_providers(
        providers: Vec<SearchProvider>,
        configuration_error: bool,
    ) -> Self {
        Self::with_client(
            providers,
            configuration_error,
            Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(8))
                .timeout(REQUEST_DEADLINE)
                .build(),
        )
    }

    fn with_client(
        providers: Vec<SearchProvider>,
        configuration_error: bool,
        client: Result<Client, reqwest::Error>,
    ) -> Self {
        let schema_value: Value =
            serde_json::from_str(TOOL_SCHEMA).expect("the static web_search schema is valid JSON");
        let schema_hash = ContentHash::sha256(
            &serde_json::to_vec(&schema_value).expect("the static tool schema serializes"),
        );
        Self {
            schema: ToolSchema {
                name: "web_search".to_owned(),
                version: 1,
                schema: schema_value,
                schema_hash,
            },
            client,
            duckduckgo_endpoint: super::DUCKDUCKGO_ENDPOINT.to_owned(),
            providers,
            configuration_error,
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        CancellationToken, RuntimeTool, ToolCall, ToolExecutionContext, ToolOutcome, json,
    };
    use super::*;
    use hull_core::{
        AttemptId, EffectId, Generation, OwnerFence, ProjectId, RunContext, RunId, Scope, SeatId,
        TaskId, ToolCallId,
    };

    #[tokio::test]
    async fn failed_http_initialization_keeps_search_registered_and_returns_safe_error() {
        // A real reqwest builder error, without changing process TLS/network settings.
        let client = Client::builder().use_preconfigured_tls(123_u8).build();
        assert!(client.is_err());
        let tool = WebSearchTool::with_client(Vec::new(), false, client);
        assert_eq!(tool.schema().name, "web_search");
        let context = ToolExecutionContext {
            run: RunContext::new(
                RunId::new(),
                TaskId::new(),
                Scope::new(ProjectId::new(), None, None).unwrap(),
                OwnerFence::new(SeatId::new(), Generation::FIRST),
                Vec::new(),
            ),
            attempt: AttemptId::new(),
            effect: EffectId::new(),
        };
        let call = ToolCall::new(
            ToolCallId::new(),
            "web_search",
            json!({"query": "private query must not appear in diagnostics"}),
        )
        .unwrap();
        let outcome = tool
            .invoke(context.clone(), call.clone(), CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            ToolOutcome::Error { code, message }
                if code == "client_initialization_failed"
                    && message.contains("restart Hull")
                    && !message.contains("private query")
                    && !message.contains("123")
        ));
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        assert!(matches!(
            tool.invoke(context, call, cancellation).await.unwrap(),
            ToolOutcome::Cancelled
        ));
    }
}
