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

mod auth;
mod routes_routines;
