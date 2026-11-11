use super::*;

#[test]
fn auth_status_fails_instead_of_reporting_signed_out_when_credential_metadata_is_unreadable() {
    let scratch = TempDir::new().unwrap();
    let keychain_suffix = keychain_service_suffix(scratch.path());
    let data_dir = scratch.path().join("hull-data");
    hull_runtime::initialize_host_provider_routes(&data_dir).unwrap();
    fs::write(data_dir.join("provider-auth.json"), b"not json").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["auth", "status", "--json"])
        .env("HULL_DATA_DIR", &data_dir)
        .env("HULL_KEYCHAIN_SERVICE_SUFFIX", &keychain_suffix)
        .env("HOME", scratch.path().join("home"))
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("could not inspect OAuth credential status"));
    assert!(!stderr.contains("not json"));
}

#[test]
fn passive_cli_commands_do_not_read_openai_siwc_keychain() {
    let scratch = TempDir::new().unwrap();
    let keychain_suffix = keychain_service_suffix(scratch.path());
    let data_dir = scratch.path().join("hull-data");
    hull_runtime::initialize_host_provider_routes(&data_dir).unwrap();
    fs::write(
        data_dir.join("provider-auth.json"),
        r#"{"version":1,"revision":0,"profiles":{"openai_siwc":{"provider":"openai","credential_ref":"opaque-test-reference"}}}"#,
    )
    .unwrap();

    for args in [
        &["status"][..],
        &["seats"][..],
        &["projects"][..],
        &["--help"][..],
        &["--version"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .args(args)
            .env("HULL_DATA_DIR", &data_dir)
            .env("HULL_KEYCHAIN_SERVICE_SUFFIX", &keychain_suffix)
            .env("HOME", scratch.path().join("home"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "hull {args:?} unexpectedly required OpenAI SIWC Keychain access: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let status = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["auth", "status", "--json"])
        .env("HULL_DATA_DIR", &data_dir)
        .env("HULL_KEYCHAIN_SERVICE_SUFFIX", &keychain_suffix)
        .env("HOME", scratch.path().join("home"))
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "auth status should be metadata-only by default: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert!(
        status["providers"][0]["credential_reference_configured"]
            .as_bool()
            .unwrap_or(false)
    );
    assert_eq!(
        status["providers"][0]["status_checked"].as_bool(),
        Some(false)
    );
    assert!(status["providers"][0]["has_saved_session"].is_null());

    let checked = Command::new(env!("CARGO_BIN_EXE_hull"))
        .args(["auth", "status", "--check", "--json"])
        .env("HULL_DATA_DIR", &data_dir)
        .env("HULL_KEYCHAIN_SERVICE_SUFFIX", &keychain_suffix)
        .env("HOME", scratch.path().join("home"))
        .output()
        .unwrap();
    assert!(!checked.status.success());
    assert!(
        String::from_utf8_lossy(&checked.stderr)
            .contains("could not inspect OAuth credential status")
    );
}
