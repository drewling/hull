#![deny(clippy::disallowed_methods)]

use super::{
    HostMcpConfigError, HostProviderConfigError, OpenHostRuntimeError, configured_oauth_profiles,
    host_provider_routes_path, initialize_host_provider_routes, load_host_provider_routes,
    set_default_route,
};
use hull_core::ProjectId;
use hull_providers::ProviderEffort;
use std::{fs, future::Future, time::Duration};
use tokio::io::AsyncWriteExt;

mod openrouter_tool_dispatch;

async fn environment(root: &std::path::Path) -> crate::ShellEnvironment {
    crate::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap()
}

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
        .create_project(
            project,
            "Project context registration".into(),
            project_root.clone(),
        )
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
        super::open_host_runtime(
            &data_dir,
            project,
            &project_root,
            environment(directory.path()).await
        )
        .await,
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
#[expect(
    clippy::too_many_lines,
    reason = "The concurrency regression checks registrations and the resulting child process together."
)]
async fn concurrent_project_context_registration_starts_one_mcp_child() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();

    let project = ProjectId::new();
    let start_marker = directory.path().join("mcp-started");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gate_address = listener.local_addr().unwrap().to_string();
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
                    "MCP_REQUEST_GATE": gate_address,
                }
            }
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let runtime = crate::Runtime::new_with_tools(
        hull_store::Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Some(environment(directory.path()).await),
    )
    .unwrap();
    runtime
        .create_project(project, "Concurrent MCP registration".into(), project_root)
        .await
        .unwrap();

    let first_runtime = runtime.clone();
    let first_data_dir = data_dir.clone();
    let mut first = tokio::spawn(async move {
        first_runtime
            .register_host_project_context(&first_data_dir, project)
            .await
    });
    let mut gate = tokio::select! {
        result = &mut first => {
            let starts = fs::read_to_string(&start_marker).unwrap_or_default();
            let first_result = result.ok().and_then(Result::ok);
            runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
            panic!(
                "first registration returned before reaching an MCP request; child starts: {}; result: {:?}",
                starts.lines().count(),
                first_result
            );
        },
        accepted = tokio::time::timeout(Duration::from_secs(60), listener.accept()) => {
            accepted.expect("the MCP fixture must reach the request gate").unwrap().0
        }
    };
    let registration_gate = runtime.project_context_registration_gate(project).await;

    let second_runtime = runtime.clone();
    let second_data_dir = data_dir.clone();
    let (second_poll_tx, second_poll_rx) = tokio::sync::oneshot::channel();
    let second = tokio::spawn(async move {
        let registration = second_runtime.register_host_project_context(&second_data_dir, project);
        tokio::pin!(registration);
        let mut second_poll_tx = Some(second_poll_tx);
        std::future::poll_fn(|context| {
            let result = registration.as_mut().poll(context);
            if let Some(sender) = second_poll_tx.take() {
                assert!(sender.send(result.is_pending()).is_ok());
            }
            result
        })
        .await
    });
    let second_was_pending = tokio::time::timeout(Duration::from_secs(60), second_poll_rx)
        .await
        .expect("the second registration must be polled")
        .unwrap_or(false);
    let second_reached_gate = second_was_pending
        && registration_gate
            .contention_observed
            .load(std::sync::atomic::Ordering::Acquire);
    let starts_while_first_request_is_held = fs::read_to_string(&start_marker)
        .unwrap_or_default()
        .lines()
        .count();

    gate.write_all(b"1").await.unwrap();
    drop(gate);
    let first_result = first.await.ok().and_then(Result::ok);
    let second_result = second.await.ok().and_then(Result::ok);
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
async fn host_runtime_starts_without_invalid_routes_and_preserves_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let route_path = host_provider_routes_path(&data_dir);
    fs::write(&route_path, b"{").unwrap();

    let opened = crate::open_host_runtime(
        &data_dir,
        ProjectId::new(),
        &project_root,
        environment(directory.path()).await,
    )
    .await
    .unwrap();
    assert!(opened.route_settings.provider_config_unavailable);
    assert!(opened.route_settings.configured_routes.is_empty());
    assert!(matches!(
        opened.route_settings.provider_recovery_status(),
        crate::ProviderRecoveryStatus::Unavailable {
            reason: crate::PROVIDER_CHECK_FAILED_MESSAGE
        }
    ));
    assert_eq!(fs::read(&route_path).unwrap(), b"{");

    opened
        .runtime
        .shutdown(crate::ShutdownMode::Drain)
        .await
        .unwrap();
    drop(opened);
    drop(
        hull_store::Store::open(data_dir.join("hull.sqlite"))
            .expect("shutdown releases the Store coordinator lock"),
    );
}

#[test]
fn default_route_write_rejects_near_limit_rewrite_without_corrupting_config() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    initialize_host_provider_routes(data_dir).unwrap();
    let path = host_provider_routes_path(data_dir);
    let mut config: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["future_root"] = "".into();
    let before_default = config["default_route"].as_str().unwrap().to_owned();
    let next_default = "anthropic_subscription_oauth";
    let minimal = serde_json::to_vec_pretty(&config).unwrap();
    let mut next = config.clone();
    next["default_route"] = next_default.into();
    let growth = serde_json::to_vec_pretty(&next).unwrap().len() - minimal.len();
    let filler_length = crate::MAX_PROJECT_FILE_BYTES - minimal.len() - growth / 2;
    config["future_root"] = "x".repeat(filler_length).into();
    let original = serde_json::to_vec_pretty(&config).unwrap();
    next = config.clone();
    next["default_route"] = next_default.into();
    let updated = serde_json::to_vec_pretty(&next).unwrap();
    assert_eq!(before_default, "openai_siwc");
    assert!(original.len() <= crate::MAX_PROJECT_FILE_BYTES);
    assert!(updated.len() > crate::MAX_PROJECT_FILE_BYTES);
    fs::write(&path, &original).unwrap();

    assert!(set_default_route(data_dir, &hull_providers::RouteId::from(next_default)).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).is_ok());
}

#[test]
fn default_route_write_refuses_invalid_config_without_rewriting_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = host_provider_routes_path(directory.path());
    let contents = br#"{"default_route":"primary","routes":[{"id":"primary","provider_id":"shared","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"},{"id":"secondary","provider_id":"shared","provider":"anthropic","endpoint":"https://api.anthropic.com","model":"claude-haiku-5-5"}]}"#;
    fs::write(&path, contents).unwrap();

    assert!(
        set_default_route(directory.path(), &hull_providers::RouteId::from("primary")).is_err()
    );
    assert_eq!(fs::read(path).unwrap(), contents);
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
        .create_project(project, "Web tool catalog".into(), project_root)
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
        [None, None],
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
    let mut contents = vec![b'x'; crate::MAX_PROJECT_FILE_BYTES + 1];
    contents.extend_from_slice(b"private-config-marker");
    fs::write(host_provider_routes_path(directory.path()), contents).unwrap();

    let Err(error) = load_host_provider_routes(directory.path()) else {
        panic!("oversized route config should be rejected");
    };
    assert_eq!(error.to_string(), "Provider settings could not be read.");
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
    assert_eq!(error.to_string(), "Provider settings are invalid.");
}

#[test]
fn malformed_route_json_retains_parse_cause_without_echoing_config() {
    use std::error::Error as _;

    let directory = tempfile::tempdir().unwrap();
    fs::write(host_provider_routes_path(directory.path()), b"not json").unwrap();

    let Err(error) = load_host_provider_routes(directory.path()) else {
        panic!("malformed route config should be rejected");
    };
    assert_eq!(error.to_string(), "Provider settings are invalid.");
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
    assert_eq!(error.to_string(), "Provider settings are invalid.");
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
fn shared_oauth_route_uses_base_profile_and_follows_its_sign_out() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"},{"id":"other","provider_id":"openai-other","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1-sol","auth":"openai_siwc","credential_route":"main"}]}"#,
    ).unwrap();
    let auth = directory.path().join("provider-auth.json");
    fs::write(
        &auth,
        r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();
    let routes = load_host_provider_routes(directory.path()).unwrap();
    assert_eq!(routes.route_summaries.len(), 2);
    assert!(
        routes
            .route_summaries
            .iter()
            .all(|route| route.has_credential_metadata)
    );
    let profiles = super::configured_oauth_profiles(directory.path()).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].route_id, "main");
    fs::remove_file(auth).unwrap();
    let signed_out = load_host_provider_routes(directory.path()).unwrap();
    assert!(
        signed_out
            .route_summaries
            .iter()
            .all(|route| !route.has_credential_metadata)
    );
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
fn chat_completions_route_takes_endpoint_and_key_variable_from_a_preset() {
    let directory = tempfile::tempdir().unwrap();
    let write = |routes: &str| {
        fs::write(
            host_provider_routes_path(directory.path()),
            format!(r#"{{"default_route":"local","routes":[{routes}]}}"#),
        )
        .unwrap();
    };
    write(
        r#"{"id":"local","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"llama3.2:latest"},
           {"id":"fast","provider_id":"groq","provider":"chat_completions","preset":"groq","model":"llama-3.3-70b-versatile"},
           {"id":"mine","provider_id":"vllm","provider":"chat_completions","endpoint":"https://llm.example.com/v1","api_key_env":"MY_LLM_KEY","model":"org/model"}"#,
    );

    let routes = load_host_provider_routes(directory.path()).unwrap();
    assert_eq!(routes.routes.len(), 3);
    assert_eq!(routes.routes[0].endpoint(), "http://localhost:11434/v1");
    assert!(routes.routes[0].credential.is_none());
    assert!(routes.route_summaries[0].allows_keyless);
    assert!(!routes.route_summaries[1].allows_keyless);
    assert!(!routes.route_summaries[2].allows_keyless);
    assert_eq!(
        routes.routes[1].endpoint(),
        "https://api.groq.com/openai/v1"
    );
    assert!(routes.routes[1].credential.is_some());
    assert_eq!(routes.route_summaries[0].provider_name, "OpenAI-compatible");

    write(
        r#"{"id":"remote","provider_id":"custom","provider":"chat_completions","endpoint":"https://llm.example.com/v1","model":"model"}"#,
    );
    let explicit_keyless = load_host_provider_routes(directory.path()).unwrap();
    assert!(explicit_keyless.route_summaries[0].allows_keyless);
    assert!(!explicit_keyless.route_summaries[0].has_credential_metadata);

    write(
        r#"{"id":"local","provider_id":"x","provider":"chat_completions","preset":"nonesuch","model":"m"}"#,
    );
    assert!(load_host_provider_routes(directory.path()).is_err());
    write(
        r#"{"id":"local","provider_id":"x","provider":"openai","endpoint":"https://api.openai.com/v1","api_key_env":"OPENAI_API_KEY","model":"m"}"#,
    );
    assert!(load_host_provider_routes(directory.path()).is_err());
}
