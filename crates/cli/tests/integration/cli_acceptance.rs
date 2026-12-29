mod cli_help;
mod cli_init;
mod cli_missing_profile;
mod cli_transcript_fragments;
mod cli_truncation;
mod command_project;
mod keyless_routes;

use std::{fs, path::Path, process::Command, sync::Arc};

use hull_cli::{self as cli, parse_args};
use hull_core::{ContentBlock, Message, ProjectId, Role, SeatId};
use hull_providers::{ProviderError, ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

fn route() -> Route {
    Route::new(
        RouteId::from("cli-test-route"),
        ProviderId::from("cli-test-provider"),
        "https://example.invalid",
        "cli-test-model",
        None,
    )
}

async fn wait_for_app(data_dir: &Path) {
    let args = ["projects".to_owned(), "--json".to_owned()];
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while cli::execute_in_app(data_dir, &args)
            .await
            .expect("probe CLI endpoint")
            .is_none()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("CLI endpoint became ready");
}

mod auth;
