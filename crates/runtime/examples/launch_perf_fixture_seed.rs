//! Seeds an isolated, minimal Runtime-backed launch fixture for ADR 0007.
//!
//! Run through scripts/cargo-gate:
//! `cargo run -p hull-runtime --example launch_perf_fixture_seed -- <empty-data-dir>`.
//! The app can then open that directory with `--data-dir <empty-data-dir>`.

use hull_core::{CommandId, ProjectId, SeatId};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::{ProjectLeadState, Store};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
use tokio::runtime::Runtime as TokioRuntime;
use uuid::Uuid;

const PROJECT_ID: u128 = 0x4875_6c6c_4c61_756e_6368_0000_0000_0001;
const SEAT_ID: u128 = 0x4875_6c6c_4c61_756e_6368_0000_0000_0002;
const PROJECT_NAME: &str = "Launch Fixture";
const SEAT_NAME: &str = "Launch Seat";

fn main() -> ExitCode {
    let Some(root) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: launch_perf_fixture_seed <empty-data-dir>");
        return ExitCode::from(2);
    };

    let result = TokioRuntime::new()
        .map_err(|error| Box::new(error) as Box<dyn Error>)
        .and_then(|tokio| tokio.block_on(seed(&root)));
    match result {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("launch_perf_fixture_seed: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn seed(root: &Path) -> Result<String, Box<dyn Error>> {
    if root.exists() && fs::read_dir(root)?.next().is_some() {
        return Err(format!("{} is not empty; refusing to modify it", root.display()).into());
    }
    fs::create_dir_all(root)?;
    let project_root = root.join("workspace");
    fs::create_dir_all(&project_root)?;

    let project = ProjectId::from_uuid(Uuid::from_u128(PROJECT_ID));
    let seat = SeatId::from_uuid(Uuid::from_u128(SEAT_ID));
    fs::write(root.join("project-id"), format!("{project}\n"))?;

    let store = Store::open(root.join("hull.sqlite"))?;
    let runtime = Runtime::new(store, root.join("artifacts"), Vec::new(), Vec::new())?;
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: PROJECT_NAME.to_owned(),
            root: Some(project_root),
        })
        .await?;
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: SEAT_NAME.to_owned(),
            role: "Builder".to_owned(),
        })
        .await?;

    let projects = runtime.list_projects(0, 2).await?;
    if projects.projects.len() != 1
        || projects.projects[0].id != project
        || projects.projects[0].name != PROJECT_NAME
        || projects.next_offset.is_some()
    {
        return Err("Runtime project-list verification failed".into());
    }
    let roster = runtime.project_roster(project, 1).await?;
    if roster.seats.len() != 1
        || roster.seats[0].id != seat
        || roster.seats[0].name != SEAT_NAME
        || roster.has_more
    {
        return Err("Runtime bounded-roster verification failed".into());
    }
    runtime.shutdown(ShutdownMode::Drain).await?;

    // App and CLI bootstrap both resolve their default project from this data-dir marker.
    let (reopened, selected_project) = hull_runtime::cli::open_runtime(root).await?;
    if selected_project != project {
        return Err("default launch selected an unexpected project".into());
    }
    let selected_roster = reopened.project_roster(selected_project, 2).await?;
    let designation = reopened.project_lead_designation(selected_project).await?;
    let Some(lead_seat) = designation
        .seat
        .filter(|_| designation.state == ProjectLeadState::Designated)
    else {
        return Err("default launch did not designate a project lead".into());
    };
    if selected_roster.seats.len() != 2
        || !selected_roster
            .seats
            .iter()
            .any(|selected| selected.id == seat && selected.name == SEAT_NAME)
        || !selected_roster
            .seats
            .iter()
            .any(|selected| selected.id == lead_seat)
        || selected_roster.has_more
        || lead_seat == seat
    {
        return Err(format!(
            "default launch roster verification failed: seeded seat persisted={}, lead present={}, seat count={}, truncated={}",
            selected_roster.seats.iter().any(|selected| selected.id == seat && selected.name == SEAT_NAME),
            selected_roster.seats.iter().any(|selected| selected.id == lead_seat),
            selected_roster.seats.len(),
            selected_roster.has_more
        )
        .into());
    }
    reopened.shutdown(ShutdownMode::Drain).await?;

    Ok(format!(
        "seeded {} with 1 project ({PROJECT_NAME}) and 1 seeded seat ({SEAT_NAME}). Default Runtime launch selected project {project}. Final roster verified: 2 seats, including the seeded seat and a distinct designated Lead.",
        root.display()
    ))
}
