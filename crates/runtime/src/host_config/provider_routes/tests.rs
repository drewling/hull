#![deny(clippy::disallowed_methods)]

use super::{
    HostProviderConfigError, configured_oauth_profiles, host_provider_routes_path,
    initialize_host_provider_routes, load_host_provider_routes,
    load_host_provider_routes_with_manager_factory, set_default_route,
};
use hull_core::ProjectId;
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::AsyncWriteExt;

async fn environment(root: &std::path::Path) -> crate::ShellEnvironment {
    crate::capture_login_shell_environment(
        std::path::Path::new("/bin/sh"),
        vec![("HOME".into(), root.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_project_registration_reuses_one_host_mcp_child() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let start_marker = directory.path().join("mcp-started");
    let exit_marker = directory.path().join("mcp-exited");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gate_address = listener.local_addr().unwrap().to_string();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    let config = serde_json::json!({
        "mcpServers": {
            "fixture": {
                "command": "python3", "cwd": project_root,
                "args": [fixture.to_string_lossy(), "stdio"],
                "env": {
                    "MCP_START_MARKER": start_marker,
                    "MCP_EXIT_MARKER": exit_marker,
                    "MCP_REQUEST_GATE": gate_address
                }
            }
        }
    });
    fs::write(
        data_dir.join("mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let env = environment(directory.path()).await;
    let runtime = super::open_project_free_host_runtime(&data_dir, env)
        .await
        .unwrap()
        .runtime;
    assert!(
        !start_marker.exists(),
        "open must not launch the host child"
    );
    // Two first callers share one connection attempt.
    let starts = tokio::spawn({
        let runtime = runtime.clone();
        async move {
            tokio::join!(
                runtime.start_host_mcp_for("mcp__fixture__echo"),
                runtime.start_host_mcp_for("mcp__fixture__echo")
            )
        }
    });
    let mut gate = tokio::time::timeout(Duration::from_secs(60), listener.accept())
        .await
        .expect("host MCP must reach the request gate")
        .unwrap()
        .0;
    assert_eq!(
        fs::read_to_string(&start_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1
    );
    gate.write_all(b"1").await.unwrap();
    drop(gate);
    let (first, second) = starts.await.unwrap();
    first.unwrap();
    second.unwrap();
    assert!(matches!(
        runtime.test_host_mcp_server("fixture".into()).await.unwrap(),
        crate::HostMcpTestResult::Connected(tools) if tools == ["mcp__fixture__echo"]
    ));
    assert_eq!(
        fs::read_to_string(&start_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "testing a live server reuses the session agents use"
    );
    let project = ProjectId::new();
    runtime
        .create_project(project, "Concurrent MCP registration".into(), project_root)
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        runtime.register_host_project_context(&data_dir, project),
        runtime.register_host_project_context(&data_dir, project),
    );
    first.unwrap();
    second.unwrap();
    assert!(runtime.has_project_context(project));
    assert_eq!(
        fs::read_to_string(&start_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    assert!(exit_marker.exists(), "shutdown closes the host child");
}

#[tokio::test]
async fn repaired_shell_environment_requeues_deferred_host_mcp() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    let project_root = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_root).unwrap();
    let start_marker = directory.path().join("mcp-started");
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    fs::write(
        data_dir.join("mcp.json"),
        serde_json::to_vec(&serde_json::json!({
            "mcpServers": {
                "fixture": {
                    "command": "python3", "cwd": project_root,
                    "args": [fixture.to_string_lossy(), "stdio"],
                    "env": { "MCP_START_MARKER": start_marker }
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let shell_environment = crate::ShellEnvironmentState::default();
    let runtime = super::open_project_free_host_runtime(&data_dir, shell_environment)
        .await
        .unwrap()
        .runtime;

    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    assert!(
        !start_marker.exists(),
        "missing shell must not start stdio MCP"
    );

    runtime.replace_shell_environment(environment(directory.path()).await);
    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    assert!(
        runtime
            .scope_tools(None)
            .unwrap()
            .contains_key("mcp__fixture__echo")
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_failed_host_mcp_shutdown_keeps_that_server_unavailable_without_blocking_another() {
    use tokio::io::AsyncWriteExt;

    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    let exit_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit_address = exit_listener.local_addr().unwrap().to_string();
    let path = data_dir.join("mcp.json");
    let server = |environment: serde_json::Value| {
        serde_json::json!({
            "command": "python3", "cwd": directory.path(),
            "args": [fixture.to_string_lossy(), "stdio"],
            "env": environment
        })
    };
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "mcpServers": {
                "stuck": server(serde_json::json!({
                    "MCP_EXIT_NOTIFY": exit_address,
                    "MCP_EXIT_GATE": "1"
                }))
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let runtime =
        super::open_project_free_host_runtime(&data_dir, environment(directory.path()).await)
            .await
            .unwrap()
            .runtime;
    runtime
        .start_host_mcp_for("mcp__stuck__echo")
        .await
        .unwrap();

    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "mcpServers": {
                "stuck": server(serde_json::json!({ "MCP_EXIT_NOTIFY": exit_address, "MCP_EXIT_GATE": "1", "CHANGED": "1" })),
                "other": server(serde_json::json!({}))
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let permit = runtime
        .inner
        .host_mcp_mutation_gate
        .acquire()
        .await
        .unwrap();
    runtime.refresh_host_mcp().await.unwrap();
    drop(permit);
    runtime.host_mcp_connected().await;

    assert!(
        runtime
            .scope_tools(None)
            .unwrap()
            .contains_key("mcp__other__echo"),
        "an unrelated server connects after the failed shutdown"
    );
    assert!(matches!(
        runtime
            .host_mcp_servers()
            .await
            .unwrap()
            .into_iter()
            .find(|server| server.name == "stuck")
            .unwrap()
            .status,
        crate::HostMcpRecordedStatus::Skipped
    ));

    let mut gate = tokio::time::timeout(Duration::from_secs(10), exit_listener.accept())
        .await
        .expect("failed shutdown must remain owned for cleanup")
        .unwrap()
        .0;
    gate.write_all(b"1").await.unwrap();
    assert!(matches!(
        runtime.shutdown(crate::ShutdownMode::Drain).await,
        Err(crate::RuntimeError::McpShutdown)
    ));
}

#[tokio::test]
async fn idle_host_mcp_child_stops_and_the_next_run_starts_it_again() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let start_marker = directory.path().join("mcp-started");
    let exit_marker = directory.path().join("mcp-exited");
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    let config = serde_json::json!({
        "mcpServers": {
            "fixture": {
                "command": "python3",
                "cwd": directory.path(),
                "args": [fixture.to_string_lossy(), "stdio"],
                "env": {
                    "MCP_START_MARKER": start_marker,
                    "MCP_EXIT_MARKER": exit_marker
                }
            }
        }
    });
    fs::write(
        data_dir.join("mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let env = environment(directory.path()).await;
    let runtime = super::open_project_free_host_runtime(&data_dir, env)
        .await
        .unwrap()
        .runtime;
    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    let starts = || {
        fs::read_to_string(&start_marker)
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(starts(), 1);

    // Servers stay up while recently used, then stop; the connection is already made, so only
    // the idle timer is on the paused clock.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(4 * 60)).await;
    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    tokio::time::advance(Duration::from_secs(4 * 60)).await;
    assert!(!exit_marker.exists(), "a used server keeps running");
    tokio::time::advance(Duration::from_secs(2 * 60)).await;
    while !exit_marker.exists() {
        tokio::task::yield_now().await;
    }
    tokio::time::resume();

    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    assert_eq!(starts(), 2, "the next run starts the server again");
    assert!(
        runtime
            .scope_tools(None)
            .unwrap()
            .keys()
            .any(|name| name.starts_with("mcp__fixture__"))
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn host_mcp_retries_after_a_temporary_registry_read_failure() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    let config = serde_json::json!({
        "mcpServers": {
            "fixture": {
                "command": "python3", "cwd": directory.path(),
                "args": [fixture.to_string_lossy(), "stdio"]
            }
        }
    });
    let path = data_dir.join("mcp.json");
    fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let runtime =
        super::open_project_free_host_runtime(&data_dir, environment(directory.path()).await)
            .await
            .unwrap()
            .runtime;
    fs::write(&path, b"{").unwrap();
    assert!(
        runtime
            .start_host_mcp_for("mcp__fixture__echo")
            .await
            .is_err()
    );
    fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    assert!(
        runtime
            .scope_tools(None)
            .unwrap()
            .contains_key("mcp__fixture__echo")
    );
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

/// An HTTP server that forgets its session (Google Drive, after a while) must not leave every
/// later call failing: the next run connects a fresh session.
#[tokio::test]
async fn host_http_server_that_ended_its_session_is_reconnected_by_the_next_run() {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};

    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let initialize_log = directory.path().join("initialize.log");
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../mcp/tests/fixtures/server.py");
    let mut server = tokio::process::Command::new("python3")
        .arg(fixture)
        .arg("http")
        .env("MCP_LIFECYCLE", "initialize")
        .env("MCP_INIT_LOG", &initialize_log)
        .env("MCP_EXPIRE_ON_CALL", directory.path().join("expired"))
        .env("MCP_CALL_LOG", directory.path().join("calls.jsonl"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let ready = lines.next_line().await.unwrap().unwrap();
    let port = ready.strip_prefix("READY ").unwrap();
    fs::write(
        data_dir.join("mcp.json"),
        serde_json::to_vec(&serde_json::json!({
            "mcpServers": { "fixture": { "type": "http", "url": format!("http://127.0.0.1:{port}/mcp") } }
        }))
        .unwrap(),
    )
    .unwrap();
    let env = environment(directory.path()).await;
    let runtime = super::open_project_free_host_runtime(&data_dir, env)
        .await
        .unwrap()
        .runtime;
    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    let registration = || {
        runtime
            .scope_tools(None)
            .unwrap()
            .into_iter()
            .find_map(|(name, tool)| {
                let hash = tool.schema().schema_hash.clone();
                match tool.backend {
                    crate::ToolBackend::Mcp {
                        session,
                        catalog_revision,
                        ..
                    } if name == "mcp__fixture__echo" => Some((session, catalog_revision, hash)),
                    _ => None,
                }
            })
            .unwrap()
    };
    let (session, revision, schema_hash) = registration();
    let call = hull_core::McpCall::new(
        hull_core::RunContext {
            run: hull_core::RunId::new(),
            owner: hull_core::SeatId::new(),
            target: hull_core::RunTarget::Project {
                project: ProjectId::new(),
                task: hull_core::TaskId::new(),
            },
        },
        hull_core::ToolCall::new(
            hull_core::ToolCallId::new(),
            "echo",
            serde_json::json!({ "text": "hello" }),
        )
        .unwrap(),
        revision,
        schema_hash,
        hull_core::Timestamp::from_utc(
            hull_core::Timestamp::now().as_utc() + Duration::from_secs(30),
        )
        .unwrap(),
    );
    session
        .invoke_with_dispatch_hook(&call, &tokio_util::sync::CancellationToken::new(), || ())
        .await
        .unwrap_err();
    assert!(session.is_lost());

    // Reconnecting a lost server is reserved for the call that needs it. Preparing the next
    // ordinary turn must leave this slow HTTP reconnect alone.
    runtime.start_pending_host_mcp().await.unwrap();
    assert_eq!(
        fs::read_to_string(&initialize_log).unwrap().lines().count(),
        1
    );

    runtime
        .start_host_mcp_for("mcp__fixture__echo")
        .await
        .unwrap();
    let (fresh, revision, _) = registration();
    assert!(!std::sync::Arc::ptr_eq(&session, &fresh));
    assert_eq!(
        fs::read_to_string(&initialize_log).unwrap().lines().count(),
        2
    );
    let mut retry = call.clone();
    retry.catalog_revision = revision;
    fresh
        .invoke_with_dispatch_hook(&retry, &tokio_util::sync::CancellationToken::new(), || ())
        .await
        .unwrap();
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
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
    assert!(config["routes"][0]["max_output_tokens"].is_null());
    assert!(config["routes"][0]["connect_timeout_seconds"].is_null());
    assert_eq!(config["routes"][1]["endpoint"], "https://api.anthropic.com");
    assert_eq!(config["routes"][1]["model"], "claude-haiku-5-5");
    assert_eq!(config["routes"][1]["auth"], "anthropic_subscription_oauth");
    assert_eq!(config["routes"][1]["effort"], "low");
    assert!(config["routes"][1]["max_output_tokens"].is_null());
    assert!(config["routes"][1]["connect_timeout_seconds"].is_null());
    let profiles = configured_oauth_profiles(&data_dir).unwrap();
    assert_eq!(profiles.len(), 2);

    fs::write(&path, b"operator-owned config").unwrap();
    initialize_host_provider_routes(&data_dir).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"operator-owned config");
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
fn unsafe_or_unreadable_route_config_is_rejected_without_exposing_its_contents() {
    use std::error::Error as _;

    let mut oversized = vec![b'x'; crate::MAX_PROJECT_FILE_BYTES + 1];
    oversized.extend_from_slice(b"private-config-marker");
    for (name, contents, expected_message, has_json_cause) in [
        (
            "oversized settings",
            oversized,
            "Provider settings could not be read.",
            false,
        ),
        (
            "credentials in endpoint",
            br#"{"default_route":"main","routes":[{"id":"main","provider_id":"p","provider":"openai","endpoint":"https://user:secret@example.test/v1","model":"m"}]}"#.to_vec(),
            "Provider settings are invalid.",
            false,
        ),
        (
            "malformed JSON",
            b"not json".to_vec(),
            "Provider settings are invalid.",
            true,
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        fs::write(host_provider_routes_path(directory.path()), contents).unwrap();

        let Err(error) = load_host_provider_routes(directory.path()) else {
            panic!("{name} must be rejected");
        };
        assert_eq!(error.to_string(), expected_message, "{name}");
        assert!(
            !error.to_string().contains("private-config-marker"),
            "{name} must not expose settings contents"
        );
        assert_eq!(
            error
                .source()
                .is_some_and(|source| source.downcast_ref::<serde_json::Error>().is_some()),
            has_json_cause,
            "{name} parse cause"
        );
    }
}

#[test]
fn shared_oauth_route_uses_base_profile_and_follows_its_sign_out() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc","max_output_tokens":8192,"connect_timeout_seconds":10,"stream_idle_timeout_seconds":600},{"id":"other","provider_id":"openai-other","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1-sol","auth":"openai_siwc","credential_route":"main","max_output_tokens":32768,"connect_timeout_seconds":30,"stream_idle_timeout_seconds":null}]}"#,
    ).unwrap();
    let auth = directory.path().join("provider-auth.json");
    fs::write(
        &auth,
        r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();
    let routes = load_host_provider_routes(directory.path()).unwrap();
    assert_eq!(routes.route_summaries.len(), 2);
    // Loading drops the old seed's cap and copied default timeouts from the file; values the user
    // chose stay.
    let caps: Vec<_> = routes
        .request_defaults
        .iter()
        .map(|(_, defaults)| defaults.max_output_tokens)
        .collect();
    assert_eq!(caps, [None, Some(32768)]);
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(host_provider_routes_path(directory.path())).unwrap())
            .unwrap();
    let main = saved["routes"][0].as_object().unwrap();
    for field in [
        "max_output_tokens",
        "connect_timeout_seconds",
        "stream_idle_timeout_seconds",
    ] {
        assert!(!main.contains_key(field), "{field}");
    }
    assert_eq!(saved["routes"][1]["max_output_tokens"], 32768);
    assert_eq!(saved["routes"][1]["connect_timeout_seconds"], 30);
    assert!(saved["routes"][1]["stream_idle_timeout_seconds"].is_null());
    assert!(
        saved["routes"][1]
            .as_object()
            .unwrap()
            .contains_key("stream_idle_timeout_seconds")
    );
    assert!(
        routes
            .route_summaries
            .iter()
            .all(|route| route.has_credential_metadata)
    );
    // A symlinked file is never rewritten, but its routes still load.
    let linked = tempfile::tempdir().unwrap();
    let original = directory.path().join("routes-original.json");
    fs::write(
        &original,
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc","max_output_tokens":8192}]}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&original, host_provider_routes_path(linked.path())).unwrap();
    let linked_routes = load_host_provider_routes(linked.path()).unwrap();
    assert_eq!(linked_routes.route_summaries.len(), 1);
    assert!(fs::read_to_string(&original).unwrap().contains("8192"));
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
fn aliases_share_one_openai_sign_in_manager_per_load() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"},{"id":"alias","provider_id":"openai-alias","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1-sol","auth":"openai_siwc","credential_route":"main"}]}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":1,"profiles":{"main":{"provider":"openai","credential_ref":"opaque-ref"}}}"#,
    )
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_factory = Arc::clone(&calls);

    load_host_provider_routes_with_manager_factory(directory.path(), move |data_dir| {
        calls_for_factory.fetch_add(1, Ordering::Relaxed);
        hull_providers::adapters::OpenAiSiwcSessionManager::new(data_dir)
    })
    .unwrap();

    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn oauth_aliases_share_only_their_accounts_session_manager() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        host_provider_routes_path(directory.path()),
        r#"{"default_route":"first","routes":[{"id":"first","provider_id":"openai-first","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"},{"id":"first-alias","provider_id":"openai-first-alias","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6.1","auth":"openai_siwc","credential_route":"first"},{"id":"second","provider_id":"openai-second","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6","auth":"openai_siwc"}]}"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("provider-auth.json"),
        r#"{"version":1,"profiles":{"first":{"provider":"openai","credential_ref":"first-account"},"second":{"provider":"openai","credential_ref":"second-account"}}}"#,
    )
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_factory = Arc::clone(&calls);

    load_host_provider_routes_with_manager_factory(directory.path(), move |data_dir| {
        calls_for_factory.fetch_add(1, Ordering::Relaxed);
        hull_providers::adapters::OpenAiSiwcSessionManager::new(data_dir)
    })
    .unwrap();

    assert_eq!(calls.load(Ordering::Relaxed), 2);
}
