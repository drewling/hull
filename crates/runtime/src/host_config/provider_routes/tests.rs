use super::{
    HostMcpConfigError, HostProviderConfigError, OpenHostRuntimeError, RouteEntry,
    configured_connect_timeout, configured_oauth_profiles, configured_stream_idle_timeout,
    default_oauth_routes, host_provider_routes_path, initialize_host_provider_routes,
    load_host_provider_routes, valid_model_id,
};
use hull_core::{CommandId, ProjectId};
use hull_providers::ProviderEffort;
use std::{fs, time::Duration};

#[tokio::test]
async fn project_context_registration_and_startup_preserve_file_errors() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let runtime = crate::Runtime::new(
        hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(crate::RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Project context registration".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();

    fs::write(project_root.join(".mcp.json"), b"{").unwrap();
    assert!(matches!(
        runtime
            .register_host_project_context(&data_dir, project)
            .await,
        Err(OpenHostRuntimeError::McpConfig(
            HostMcpConfigError::InvalidJson(_)
        ))
    ));
    assert!(
        !runtime
            .inner
            .project_host_contexts
            .read()
            .unwrap()
            .contains_key(&project)
    );

    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    assert!(matches!(
        super::open_host_runtime(&data_dir, project, &project_root).await,
        Err(OpenHostRuntimeError::McpConfig(
            HostMcpConfigError::InvalidJson(_)
        ))
    ));

    fs::remove_dir_all(&project_root).unwrap();
    fs::write(&project_root, "not a directory").unwrap();
    let runtime = crate::Runtime::new(
        hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    assert!(matches!(
        runtime
            .register_host_project_context(&data_dir, project)
            .await,
        Err(OpenHostRuntimeError::ProjectRoot(_))
    ));
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn concurrent_project_context_registration_starts_one_mcp_child() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();

    let project = ProjectId::new();
    let start_marker = directory.path().join("mcp-started");
    let request_waiting_marker = directory.path().join("mcp-request-waiting");
    let request_release = directory.path().join("mcp-request-release");
    let exit_marker = directory.path().join("mcp-exited");
    let call_log = directory.path().join("mcp-calls");
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    let config = serde_json::json!({
        "mcpServers": {
            "fixture": {
                "type": "stdio",
                "command": "python3",
                "args": [fixture.to_string_lossy(), "stdio"],
                "env": {
                    "MCP_CALL_LOG": call_log,
                    "MCP_START_MARKER": start_marker,
                    "MCP_EXIT_MARKER": exit_marker,
                    "MCP_REQUEST_WAITING_MARKER": request_waiting_marker,
                    "MCP_REQUEST_RELEASE": request_release,
                }
            }
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let runtime = crate::Runtime::new(
        hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(crate::RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Concurrent MCP registration".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();

    let first_runtime = runtime.clone();
    let first_data_dir = data_dir.clone();
    let mut first = tokio::spawn(async move {
        first_runtime
            .register_host_project_context(&first_data_dir, project)
            .await
    });
    let first_finished_before_mcp = tokio::select! {
        result = &mut first => Some(result),
        () = async {
            while fs::read_to_string(&request_waiting_marker)
                .map(|contents| contents.lines().count())
                .unwrap_or_default()
                < 1
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        } => None,
    };
    let first_reached_mcp = first_finished_before_mcp.is_none();
    if let Some(result) = first_finished_before_mcp {
        let starts = fs::read_to_string(&start_marker).unwrap_or_default();
        fs::write(&request_release, "continue").unwrap();
        let first_result = result.ok().and_then(Result::ok);
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
        panic!(
            "first registration returned before reaching an MCP request; child starts: {}; result: {:?}",
            starts.lines().count(),
            first_result
        );
    }
    let registration_gate = runtime.project_context_registration_gate(project).await;

    let second_runtime = runtime.clone();
    let second_data_dir = data_dir.clone();
    let mut second = tokio::spawn(async move {
        second_runtime
            .register_host_project_context(&second_data_dir, project)
            .await
    });
    let second_finished_before_gate = tokio::select! {
        result = &mut second => Some(result),
        () = async {
            while !registration_gate
                .contention_observed
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        } => None,
    };
    let second_reached_gate = second_finished_before_gate.is_none();
    let starts_while_first_request_is_held = fs::read_to_string(&start_marker)
        .unwrap_or_default()
        .lines()
        .count();

    fs::write(&request_release, "continue").unwrap();
    let first_result = first.await.ok().and_then(Result::ok);
    let second_result = if let Some(result) = second_finished_before_gate {
        result.ok().and_then(Result::ok)
    } else {
        second.await.ok().and_then(Result::ok)
    };
    let installed_context = runtime
        .inner
        .project_host_contexts
        .read()
        .unwrap()
        .contains_key(&project);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    let child_exited = exit_marker.exists();
    let starts = fs::read_to_string(&start_marker).unwrap_or_default();

    assert!(
        first_reached_mcp,
        "first registration should reach an MCP request"
    );
    assert!(
        second_reached_gate,
        "second registration should queue on the held project gate"
    );
    assert_eq!(
        starts_while_first_request_is_held, 1,
        "only the first MCP child should start while its request is held"
    );
    assert!(first_result.is_some(), "first registration should succeed");
    assert!(second_result.is_some(), "same-root retry should succeed");
    assert!(installed_context, "one project context should be installed");
    assert!(child_exited, "Runtime shutdown should close the MCP child");
    assert_eq!(
        starts.lines().count(),
        1,
        "concurrent registration should not launch a duplicate MCP child"
    );
}

#[tokio::test]
async fn host_runtime_preserves_invalid_route_config_and_releases_store_lock() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    fs::write(host_provider_routes_path(&data_dir), b"{").unwrap();

    assert!(matches!(
        crate::open_host_runtime(&data_dir, ProjectId::new(), &project_root).await,
        Err(OpenHostRuntimeError::ProviderConfig(
            HostProviderConfigError::InvalidJson(_)
        ))
    ));

    let _store = hull_store::Store::open(data_dir.join("hull.sqlite"))
        .expect("failed startup releases the Store coordinator lock");
}

#[tokio::test]
async fn host_runtime_uses_fallback_root_when_project_has_no_root() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let runtime = crate::Runtime::new(
        hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(crate::RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Fallback root startup".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();

    let opened = super::open_host_runtime(&data_dir, project, &project_root)
        .await
        .unwrap();
    let configured_root = opened
        .runtime
        .inner
        .hook_config_paths
        .as_ref()
        .map(|paths| paths.project_root.as_path());

    assert_eq!(
        configured_root
            .map(std::fs::canonicalize)
            .transpose()
            .unwrap(),
        Some(std::fs::canonicalize(&project_root).unwrap())
    );
    opened
        .runtime
        .shutdown(crate::ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
async fn project_host_context_includes_web_tools_in_provider_catalog() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let project = ProjectId::new();
    let runtime = crate::Runtime::new(
        hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(crate::RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Web tool catalog".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();

    runtime
        .register_host_project_context(&data_dir, project)
        .await
        .unwrap();
    {
        let contexts = runtime.inner.project_host_contexts.read().unwrap();
        let context = contexts.get(&project).unwrap();
        for name in ["web_search", "web_fetch"] {
            assert!(context.tools.contains_key(name), "missing {name}");
        }
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[test]
fn host_runtime_registers_skill_tool_without_a_user_home() {
    let directory = tempfile::tempdir().unwrap();
    let tools = crate::tools::host_tool_registrations_with_user_root(
        ProjectId::new(),
        directory.path(),
        directory.path(),
        None,
    );

    assert!(tools.iter().any(|tool| tool.schema().name == "skill"));
}

#[test]
fn initializes_default_oauth_routes_and_never_overwrites_existing_config() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("new-data");
    initialize_host_provider_routes(&data_dir).unwrap();
    let path = host_provider_routes_path(&data_dir);
    let contents = fs::read(&path).unwrap();
    let config: serde_json::Value = serde_json::from_slice(&contents).unwrap();
    assert_eq!(config["default_route"], "openai_siwc");
    assert_eq!(config["routes"].as_array().unwrap().len(), 2);
    assert_eq!(config["routes"][0]["endpoint"], "https://api.openai.com/v1");
    assert_eq!(config["routes"][0]["model"], "gpt-6-luna");
    assert_eq!(config["routes"][0]["auth"], "openai_siwc");
    assert_eq!(config["routes"][0]["effort"], "low");
    assert_eq!(config["routes"][0]["max_output_tokens"], 8192);
    assert_eq!(config["routes"][0]["connect_timeout_seconds"], 10);
    assert_eq!(config["routes"][0]["stream_idle_timeout_seconds"], 600);
    assert_eq!(config["routes"][1]["endpoint"], "https://api.anthropic.com");
    assert_eq!(config["routes"][1]["model"], "claude-haiku-5-5");
    assert_eq!(config["routes"][1]["auth"], "anthropic_subscription_oauth");
    assert_eq!(config["routes"][1]["effort"], "low");
    assert_eq!(config["routes"][1]["max_output_tokens"], 8192);
    assert_eq!(config["routes"][1]["connect_timeout_seconds"], 10);
    assert_eq!(config["routes"][1]["stream_idle_timeout_seconds"], 600);
    let profiles = configured_oauth_profiles(&data_dir).unwrap();
    assert_eq!(profiles.len(), 2);

    fs::write(&path, b"operator-owned config").unwrap();
    initialize_host_provider_routes(&data_dir).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"operator-owned config");
}

#[test]
fn loads_default_route_without_persisting_credentials() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","effort":"low","max_output_tokens":128}]}"#,
    )
    .unwrap();

    let routes = load_host_provider_routes(directory.path()).unwrap();
    assert_eq!(routes.routes.len(), 1);
    assert_eq!(routes.providers.len(), 1);
    assert_eq!(routes.default_route.unwrap().as_str(), "main");
    assert!(routes.route_source.is_some());
    assert_eq!(routes.request_defaults.len(), 1);
    assert_eq!(routes.route_summaries.len(), 1);
    assert_eq!(routes.route_summaries[0].model, "gpt-6");
    assert_eq!(routes.route_summaries[0].provider_name, "OpenAI");
    assert!(routes.route_summaries[0].has_credential_metadata);
    assert_eq!(
        routes.request_defaults[0].1.effort,
        Some(ProviderEffort::Low)
    );
    assert_eq!(routes.request_defaults[0].1.max_output_tokens, Some(128));
}

#[test]
fn openrouter_model_ids_require_a_valid_namespace_model_and_variant() {
    let provider = super::ProviderKind::Openrouter;
    assert!(valid_model_id(
        provider,
        "nvidia/nemotron-3-ultra-550b-a55b:free"
    ));
    for invalid in [
        "model-without-namespace",
        "/model",
        "namespace/",
        "namespace/model:free:extra",
        "namespace/model/path",
        "namespace/model?query",
    ] {
        assert!(!valid_model_id(provider, invalid), "accepted {invalid}");
    }
}

#[test]
fn openrouter_route_rejects_untrusted_endpoint_and_oauth_auth() {
    let directory = tempfile::tempdir().unwrap();
    let path = host_provider_routes_path(directory.path());
    for (endpoint, auth) in [
        ("https://attacker.example/api/v1", "api_key"),
        ("https://openrouter.ai/api/v1?next=attacker", "api_key"),
        ("https://openrouter.ai/api/v1", "openai_siwc"),
    ] {
        let config = serde_json::json!({
            "default_route": "main",
            "routes": [{
                "id": "main",
                "provider_id": "openrouter-main",
                "provider": "openrouter",
                "endpoint": endpoint,
                "model": "nvidia/nemotron-3-ultra-550b-a55b:free",
                "auth": auth
            }]
        });
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }
}

#[test]
fn stream_idle_timeout_distinguishes_omitted_null_and_explicit_value() {
    const ROUTE: &str = r#"{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}"#;
    let omitted: RouteEntry = serde_json::from_str(ROUTE).unwrap();
    assert_eq!(
        configured_stream_idle_timeout(omitted.stream_idle_timeout_seconds).unwrap(),
        Some(Duration::from_secs(600))
    );

    let null: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":null}"))
            .unwrap();
    assert_eq!(
        configured_stream_idle_timeout(null.stream_idle_timeout_seconds).unwrap(),
        None
    );

    let explicit: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"stream_idle_timeout_seconds\":900}")).unwrap();
    assert_eq!(
        configured_stream_idle_timeout(explicit.stream_idle_timeout_seconds).unwrap(),
        Some(Duration::from_mins(15))
    );
}

#[test]
fn connect_timeout_distinguishes_omitted_and_explicit_values() {
    const ROUTE: &str = r#"{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}"#;
    let omitted: RouteEntry = serde_json::from_str(ROUTE).unwrap();
    assert_eq!(
        configured_connect_timeout(omitted.connect_timeout_seconds).unwrap(),
        Duration::from_secs(10)
    );

    let explicit: RouteEntry =
        serde_json::from_str(&ROUTE.replace('}', ",\"connect_timeout_seconds\":90}")).unwrap();
    assert_eq!(
        configured_connect_timeout(explicit.connect_timeout_seconds).unwrap(),
        Duration::from_secs(90)
    );
}

#[test]
fn config_readers_reject_invalid_connect_timeouts() {
    const ROUTE: &str = r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","connect_timeout_seconds":TIMEOUT}]}"#;
    for timeout in [0_u64.to_string(), u64::MAX.to_string()] {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            ROUTE.replace("TIMEOUT", &timeout),
        )
        .unwrap();

        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
        assert!(matches!(
            configured_oauth_profiles(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }
}

#[test]
fn config_readers_reject_invalid_stream_idle_timeouts() {
    const ROUTE: &str = r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","stream_idle_timeout_seconds":TIMEOUT}]}"#;
    for timeout in [0_u64.to_string(), u64::MAX.to_string()] {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            host_provider_routes_path(directory.path()),
            ROUTE.replace("TIMEOUT", &timeout),
        )
        .unwrap();

        assert!(matches!(
            load_host_provider_routes(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
        assert!(matches!(
            configured_oauth_profiles(directory.path()),
            Err(HostProviderConfigError::Invalid)
        ));
    }
}

#[test]
fn rejects_oversized_route_config_without_echoing_its_contents() {
    let directory = tempfile::tempdir().unwrap();
    let mut contents = vec![b'x'; super::MAX_CONFIG_BYTES + 1];
    contents.extend_from_slice(b"private-config-marker");
    fs::write(host_provider_routes_path(directory.path()), contents).unwrap();

    let Err(error) = load_host_provider_routes(directory.path()) else {
        panic!("oversized route config should be rejected");
    };
    assert_eq!(
        error.to_string(),
        "could not read provider route configuration"
    );
    assert!(!error.to_string().contains("private-config-marker"));
}

#[test]
fn rejects_zero_route_output_token_cap() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","max_output_tokens":0}]}"#,
    )
    .unwrap();

    assert!(matches!(
        load_host_provider_routes(directory.path()),
        Err(HostProviderConfigError::Invalid)
    ));
}

#[test]
fn rejects_credentials_embedded_in_provider_endpoint() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"p","provider":"openai","endpoint":"https://user:secret@example.test/v1","model":"m"}]}"#,
    )
    .unwrap();

    let Err(error) = load_host_provider_routes(directory.path()) else {
        panic!("endpoint credentials must not be accepted");
    };
    assert_eq!(error.to_string(), "provider route configuration is invalid");
}

#[test]
fn malformed_route_json_retains_parse_cause_without_echoing_config() {
    use std::error::Error as _;

    let directory = tempfile::tempdir().unwrap();
    fs::write(host_provider_routes_path(directory.path()), b"not json").unwrap();

    let Err(error) = load_host_provider_routes(directory.path()) else {
        panic!("malformed route config should be rejected");
    };
    assert_eq!(error.to_string(), "provider route configuration is invalid");
    assert!(
        error
            .source()
            .is_some_and(|source| source.downcast_ref::<serde_json::Error>().is_some())
    );
}

#[test]
fn explicit_oauth_route_rejects_malformed_auth_metadata() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":1,"profiles":{"main":{"provider":"anthropic","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();
    assert!(matches!(
        load_host_provider_routes(directory.path()),
        Err(HostProviderConfigError::AuthMetadata(_))
    ));
}

#[test]
fn oauth_route_retains_auth_metadata_cause_without_changing_message() {
    use std::error::Error as _;

    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
    )
    .unwrap();
    fs::write(directory.path().join("provider-auth.json"), b"not json").unwrap();

    let Err(error) = load_host_provider_routes(directory.path()) else {
        panic!("malformed auth metadata should be rejected");
    };
    assert_eq!(error.to_string(), "provider route configuration is invalid");
    let auth_error = error.source().expect("auth metadata error is retained");
    assert!(
        auth_error
            .source()
            .is_some_and(|source| source.downcast_ref::<serde_json::Error>().is_some())
    );
}

#[test]
fn explicit_oauth_route_loads_present_auth_profile_metadata() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();

    let profiles = super::configured_oauth_profiles(directory.path()).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].route_id, "main");
}

#[test]
fn scratch_capture_with_oauth_metadata_does_not_initialize_siwc_keychain() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();

    let routes = super::load_host_provider_routes_with_siwc_policy(directory.path(), false, |_| {
        panic!("scratch capture must not construct the SIWC Keychain manager")
    })
    .unwrap();

    assert!(routes.routes[0].credential.is_some());
    assert!(routes.route_summaries[0].has_credential_metadata);
    assert!(!directory.path().join("oauth-refresh-locks").exists());
}

#[test]
fn oauth_auth_kind_cannot_be_used_with_the_other_provider() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"anthropic-main","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude","auth":"openai_siwc"}]}"#,
    )
    .unwrap();

    assert!(matches!(
        super::configured_oauth_profiles(directory.path()),
        Err(HostProviderConfigError::Invalid)
    ));
}

#[test]
fn every_default_route_model_is_in_the_catalog_with_rates() {
    let routes: serde_json::Value = serde_json::from_str(&default_oauth_routes()).unwrap();
    for route in routes["routes"].as_array().unwrap() {
        let model = route["model"].as_str().unwrap();
        let info = hull_providers::model_info(model)
            .unwrap_or_else(|| panic!("default route model {model} is not in the catalog"));
        assert_eq!(info.provider, route["provider"].as_str().unwrap());
        assert!(
            info.rates.is_some(),
            "default route model {model} has no rates"
        );
    }
}
