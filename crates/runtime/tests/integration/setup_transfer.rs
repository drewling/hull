use hull_runtime::{
    RuntimeError, SetupChange, SetupFolderUse, SetupImportChoices, SetupMcpNeed, SetupSignIn,
    SetupValueKind, SkillSourceScope, auth::AuthProvider, open_project_free_host_runtime,
    skills::discovery::GitHubSkillRepositoryId,
};
use serde_json::{Value, json};
use std::{fs, path::Path};

async fn open(data_dir: &Path) -> hull_runtime::Runtime {
    let environment = hull_runtime::capture_login_shell_environment(
        Path::new("/bin/sh"),
        vec![("HOME".into(), data_dir.as_os_str().to_owned())],
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    open_project_free_host_runtime(data_dir, environment)
        .await
        .unwrap()
        .runtime
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// The first Mac: a configured setup plus credentials, sign-ins and history that must stay there.
async fn first_mac(data_dir: &Path, folders: &Path) -> hull_runtime::Runtime {
    write_json(
        &data_dir.join("provider-routes.json"),
        &json!({
            "default_route": "work-key",
            "routes": [
                {
                    "id": "openai_siwc", "provider_id": "openai-siwc", "provider": "openai",
                    "endpoint": "https://api.openai.com/v1", "model": "gpt-5.4", "auth": "openai_siwc",
                },
                {
                    "id": "work-key", "provider_id": "work-anthropic", "provider": "anthropic",
                    "endpoint": "https://api.anthropic.com", "model": "claude-sonnet-5-5",
                    "credential_ref": "work-account", "api_key": "SECRET-inline-route-key",
                },
            ],
        }),
    );
    fs::write(
        data_dir.join("credentials.json"),
        r#"{"work-account":"SECRET-credential"}"#,
    )
    .unwrap();
    fs::write(
        data_dir.join("provider-auth.json"),
        r#"{"openai":{"refresh_token":"SECRET-oauth"}}"#,
    )
    .unwrap();
    fs::create_dir_all(data_dir.join("mcp-auth")).unwrap();
    fs::write(data_dir.join("mcp-auth/remote.json"), "SECRET-mcp-oauth").unwrap();
    write_json(
        &data_dir.join("keymap.json"),
        &json!({ "open_palette": "cmd-shift-p" }),
    );
    write_json(
        &data_dir.join("hooks.json"),
        &json!({ "hooks": {
            "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": "./scripts/check-secrets.sh" }] }],
            "Stop": [{ "hooks": [{ "type": "command", "command": "curl -H 'Authorization: Bearer SECRET-hook' x" }] }],
        }}),
    );
    let server_folder = folders.join("server");
    fs::create_dir_all(&server_folder).unwrap();
    write_json(
        &data_dir.join("mcp.json"),
        &json!({ "mcpServers": {
            "local": {
                "command": "/usr/bin/true", "args": ["--verbose"],
                "cwd": server_folder, "env": { "GITHUB_TOKEN": "SECRET-env" }, "enabled": false,
            },
            "remote": {
                "type": "http", "url": "https://user:SECRET-pass@mcp.example.com/mcp?token=SECRET-query",
                "headers": { "Authorization": "Bearer SECRET-header" }, "enabled": false,
            },
            "unclassified": {
                "command": "/usr/bin/true", "args": ["--verbose", "value"], "enabled": false,
            },
        }}),
    );
    let runtime = open(data_dir).await;
    let skills = folders.join("skills");
    fs::create_dir_all(&skills).unwrap();
    runtime
        .register_skill_source(SkillSourceScope::User, &skills)
        .await
        .unwrap();
    runtime
        .add_github_skill_repository("anthropics/skills".into())
        .await
        .unwrap();
    runtime
}

#[tokio::test]
async fn setup_moves_to_another_mac_without_credentials_and_with_commands_off() {
    let first = tempfile::tempdir().unwrap();
    let folders = tempfile::tempdir().unwrap();
    let folders_path = fs::canonicalize(folders.path()).unwrap();
    let runtime = first_mac(first.path(), &folders_path).await;
    let exported = first.path().join("setup.hullsetup");
    let summary = runtime.export_setup(exported.clone()).await.unwrap();
    let text = fs::read_to_string(&exported).unwrap();
    assert!(
        !text.contains("SECRET"),
        "a secret reached the file:\n{text}"
    );
    assert_eq!(summary.left_out_hooks, ["Stop"]);
    assert_eq!(summary.left_out_mcp_servers, ["unclassified"]);
    assert!(text.contains("GITHUB_TOKEN") && text.contains("./scripts/check-secrets.sh"));

    // The other Mac has none of the first Mac's folders.
    drop(folders);
    let second = tempfile::tempdir().unwrap();
    let runtime = open(second.path()).await;
    let plan = runtime.plan_setup_import(exported.clone()).await.unwrap();
    assert!(
        plan.providers
            .iter()
            .any(|item| item.name == "Default model"
                && item.detail.as_deref() == Some("claude-sonnet-5-5"))
    );
    assert_eq!(plan.shortcuts[0].change, SetupChange::Add);
    assert_eq!(plan.skill_repositories[0].name, "anthropics/skills");
    for expected in [
        SetupSignIn::Account(AuthProvider::OpenAi),
        SetupSignIn::ApiKey {
            provider: "work-anthropic".into(),
        },
        SetupSignIn::McpServer("remote".into()),
    ] {
        assert!(plan.sign_ins.contains(&expected), "{:?}", plan.sign_ins);
    }
    assert_eq!(plan.folders.len(), 2);
    assert!(plan.folders.iter().all(|folder| !folder.exists));
    assert_eq!(plan.hooks.len(), 1);
    assert_eq!(plan.hooks[0].hook.command, "./scripts/check-secrets.sh");
    let local = &plan.mcp_servers[0];
    assert_eq!(local.command, "/usr/bin/true --verbose");
    assert!(local.needs.contains(&SetupMcpNeed::Value {
        kind: SetupValueKind::Environment,
        name: "GITHUB_TOKEN".into()
    }));
    let remote = &plan.mcp_servers[1];
    assert_eq!(remote.command, "https://mcp.example.com/mcp?token=");
    assert_eq!(remote.needs.len(), 2);

    // Defaults leave both folders, the hook and both servers off; the person picks a new folder
    // for the server and turns on the hook.
    let mut choices = SetupImportChoices::for_plan(&plan);
    assert_eq!(choices.folders, [None, None]);
    let chosen = fs::canonicalize(second.path()).unwrap();
    let server_index = plan
        .folders
        .iter()
        .position(|folder| folder.used_by == SetupFolderUse::McpServer("local".into()))
        .unwrap();
    choices.folders[server_index] = Some(chosen.clone());
    choices.enabled_hooks[0] = true;
    runtime.apply_setup_import(plan, choices).await.unwrap();

    let routes = read_json(&second.path().join("provider-routes.json"));
    assert_eq!(routes["default_route"], "work-key");
    let imported_route = routes["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|route| route["id"] == "work-key")
        .unwrap();
    assert_eq!(imported_route["enabled"], false);
    assert!(imported_route.get("credential_ref").is_none());
    assert!(imported_route.get("api_key_env").is_none());
    assert_eq!(
        read_json(&second.path().join("keymap.json"))["open_palette"],
        "cmd-shift-p"
    );
    let hooks = fs::read_to_string(second.path().join("hooks.json")).unwrap();
    assert!(hooks.contains("./scripts/check-secrets.sh"));
    let servers = &read_json(&second.path().join("mcp.json"))["mcpServers"];
    assert_eq!(servers["local"]["enabled"], false);
    assert_eq!(servers["local"]["cwd"], chosen.to_str().unwrap());
    assert_eq!(servers["remote"]["enabled"], false);
    assert!(
        runtime
            .host_mcp_servers()
            .await
            .unwrap()
            .iter()
            .filter(|server| !server.built_in)
            .all(|server| !server.enabled)
    );
    let repositories = runtime.github_skill_repositories().await.unwrap().sources;
    assert_eq!(
        repositories[0].id,
        GitHubSkillRepositoryId {
            owner: "anthropics".into(),
            repo: "skills".into()
        }
    );

    // Importing again finds everything in place.
    let again = runtime.plan_setup_import(exported).await.unwrap();
    assert!(
        again
            .providers
            .iter()
            .any(|item| item.name == "claude-sonnet-5-5" && item.change == SetupChange::Replace)
    );
    assert!(
        again
            .shortcuts
            .iter()
            .chain(&again.skill_repositories)
            .all(|item| item.change == SetupChange::Same)
    );
    assert_eq!(again.hooks[0].change, SetupChange::Same);
    // The local server now runs from the folder chosen here.
    assert_eq!(again.mcp_servers[0].change, SetupChange::Replace);
    assert_eq!(again.mcp_servers[1].change, SetupChange::Same);
}

#[tokio::test]
async fn a_file_that_is_not_a_setup_file_is_refused() {
    let data_dir = tempfile::tempdir().unwrap();
    let runtime = open(data_dir.path()).await;
    let file = data_dir.path().join("other.json");
    fs::write(&file, r#"{"mcpServers":{}}"#).unwrap();
    assert!(matches!(
        runtime.plan_setup_import(file).await,
        Err(RuntimeError::SetupFileInvalid)
    ));
}
