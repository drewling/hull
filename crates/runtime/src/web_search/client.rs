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
            providers,
            configuration_error,
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

#[cfg(test)]
mod tests {
    
    
    


}
