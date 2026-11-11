mod cli_help;
mod cli_init;
mod cli_missing_profile;
mod cli_truncation;
mod compact_cli;

use std::{fs, path::Path, process::Command, sync::Arc};

use hull_cli::{self as cli, parse_args};
use hull_core::{CommandId, ContentBlock, EventCursor, Message, ProjectId, Role, SeatId};
use hull_providers::{ProviderError, ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode, ToolRegistration};
use hull_store::Store;
use tempfile::TempDir;

#[test]
fn unusable_data_directory_prints_one_plain_error_and_exits_nonzero() {
    let root = TempDir::new().unwrap();
    let keychain_suffix = keychain_service_suffix(root.path());
    let data_dir = root.path().join("not-a-directory");
    fs::write(&data_dir, "file").unwrap();

    for args in [
        vec!["status"],
        vec!["-p", "/help"],
        vec!["seat", "seat-id", "send", "/help"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hull"))
            .args(args)
            .env("HULL_DATA_DIR", &data_dir)
            .env("HULL_KEYCHAIN_SERVICE_SUFFIX", &keychain_suffix)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.as_slice(), b"");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "hull: Hull could not create its data folder, so set HULL_DATA_DIR to a writable folder.\n"
        );
    }
}

fn keychain_service_suffix(scratch_dir: &Path) -> String {
    format!(
        "cli-acceptance-{}",
        scratch_dir.file_name().map_or_else(
            || std::process::id().to_string(),
            |name| name.to_string_lossy().into_owned()
        )
    )
}

fn route() -> Route {
    Route::new(
        RouteId::from("cli-test-route"),
        ProviderId::from("cli-test-provider"),
        "https://example.invalid",
        "cli-test-model",
        None,
    )
}

mod auth;
mod history;
mod restart;
mod tool_send;
