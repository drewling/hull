#![allow(dead_code, unused_imports)]
use std::{
    fs,
    net::TcpListener,
    path::Path,
    process::Command,
};

use tempfile::TempDir;

#[test]
fn pipe_cli_prints_user_prompt_veto_without_dispatching_a_provider_request() {
    let directory = TempDir::new().unwrap();
    let data_dir = directory.path().join("hull-data");
    let project_dir = directory.path().join("project");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    write_route_config(&data_dir, listener.local_addr().unwrap().port());
    fs::write(
        project_dir.join("hooks.json"),
        r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"cat >/dev/null; exit 2"}]}]}}"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["-p", "do not dispatch this prompt"])
        .current_dir(&project_dir)
        .env("HOME", directory.path().join("home"))
        .env("HULL_DATA_DIR", &data_dir)
        .env("OPENAI_API_KEY", "fixture-only")
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Prompt blocked by configured hook"));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}



fn write_route_config(data_dir: &Path, port: u16) {
    let config = serde_json::json!({
        "default_route": "fixture",
        "routes": [{
            "id": "fixture",
            "provider_id": "openai-fixture",
            "provider": "openai",
            "endpoint": format!("http://127.0.0.1:{port}/v1"),
            "model": "fixture-model",
            "auth": "api_key"
        }]
    });
    fs::write(
        data_dir.join("provider-routes.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
}




