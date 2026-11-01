use super::{
    CommandId, McpProviderGate, ProjectId, RouteId, Runtime, RuntimeCommand, SeatId,
    call_log_lines, create_fixture_project, make_mcp_runtime, marker_lines, mcp_counts,
    print_mcp_stage, process_tree_usage, run_fixture_mcp_work, stdio_registration, temporary_root,
    verify_mcp_stage, wait_for_active_provider_responses, wait_for_marker,
};
use hull_runtime::ShutdownMode;
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

struct McpProjectEvidence<'a> {
    call_log: &'a Path,
    start_marker: &'a Path,
}

pub(super) async fn run() -> Result<(), Box<dyn Error>> {
    const MCP_ROUTE: &str = "f6-mcp-fixture-route";
    let root = temporary_root(20, "mcp-cycle", 1)?;
    let project_a = ProjectId::new();
    let project_b = ProjectId::new();
    let project_root_a = root.join("project-a");
    let project_root_b = root.join("project-b");
    fs::create_dir_all(&project_root_a)?;
    fs::create_dir_all(&project_root_b)?;

    let call_log_a = root.join("mcp-a-calls.jsonl");
    let call_log_b = root.join("mcp-b-calls.jsonl");
    let start_marker_a = root.join("mcp-a-started");
    let start_marker_b = root.join("mcp-b-started");
    let exit_marker_a = root.join("mcp-a-exited");
    let exit_marker_b = root.join("mcp-b-exited");
    let registrations = vec![
        stdio_registration(
            project_a,
            &project_root_a,
            &call_log_a,
            &start_marker_a,
            &exit_marker_a,
            "project-a",
        )?,
        stdio_registration(
            project_b,
            &project_root_b,
            &call_log_b,
            &start_marker_b,
            &exit_marker_b,
            "project-b",
        )?,
    ];
    let route_id = RouteId::from(MCP_ROUTE);
    let (held, _) = tokio::sync::watch::channel(false);
    let provider_gate = Arc::new(McpProviderGate {
        active: std::sync::atomic::AtomicUsize::new(0),
        held,
    });
    let runtime = make_mcp_runtime(
        &root,
        route_id.clone(),
        provider_gate.clone(),
        registrations,
    )
    .await?;

    create_fixture_project(&runtime, project_a, &project_root_a).await?;
    create_fixture_project(&runtime, project_b, &project_root_b).await?;
    let project_a_seats = create_fixture_seats(&runtime, project_a, 20).await?;
    let isolated_seats = create_fixture_seats(&runtime, project_b, 1).await?;
    let project_b_seat = isolated_seats
        .first()
        .copied()
        .ok_or("MCP isolation fixture did not create its seat")?;
    let session_ids = run_project_a_cycle(
        runtime.clone(),
        project_a,
        &project_a_seats,
        route_id.clone(),
        provider_gate,
        call_log_a.clone(),
        start_marker_a.clone(),
    )
    .await?;

    run_project_b_isolation(
        &runtime,
        project_b,
        project_b_seat,
        route_id,
        McpProjectEvidence {
            call_log: &call_log_a,
            start_marker: &start_marker_a,
        },
        McpProjectEvidence {
            call_log: &call_log_b,
            start_marker: &start_marker_b,
        },
        &session_ids,
    )
    .await?;

    runtime.shutdown(ShutdownMode::Drain).await?;
    drop(runtime);
    wait_for_marker(&exit_marker_a).await?;
    wait_for_marker(&exit_marker_b).await?;
    println!(
        "mcp_shutdown,project_a_exited={},project_b_exited={}",
        exit_marker_a.exists(),
        exit_marker_b.exists(),
    );
    println!("mcp_artifacts,root={}", root.display());
    Ok(())
}

async fn run_project_b_isolation(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    route: RouteId,
    project_a: McpProjectEvidence<'_>,
    project_b: McpProjectEvidence<'_>,
    session_ids: &[mcp_counts::SessionId],
) -> Result<(), Box<dyn Error>> {
    run_fixture_mcp_work(runtime.clone(), project, seat, route).await?;
    mcp_counts::verify_stage(runtime, "project-isolation", Some(session_ids), 2).await?;
    if call_log_lines(project_a.call_log) != 22 || call_log_lines(project_b.call_log) != 1 {
        return Err("project-scoped MCP calls were not isolated".into());
    }
    verify_mcp_stage(project_b.call_log, project_b.start_marker, 1)?;
    println!(
        "mcp_isolation,project_a_calls={},project_b_calls={},project_a_server_starts={},project_b_server_starts={}",
        call_log_lines(project_a.call_log),
        call_log_lines(project_b.call_log),
        marker_lines(project_a.start_marker),
        marker_lines(project_b.start_marker),
    );
    Ok(())
}

async fn run_project_a_cycle(
    runtime: Runtime,
    project: ProjectId,
    seats: &[SeatId],
    route: RouteId,
    provider_gate: Arc<McpProviderGate>,
    call_log: PathBuf,
    start_marker: PathBuf,
) -> Result<Vec<mcp_counts::SessionId>, Box<dyn Error>> {
    if seats.len() != 20 {
        return Err(format!("MCP cycle requires 20 durable seats, got {}", seats.len()).into());
    }
    let first_seat = seats
        .first()
        .copied()
        .ok_or("MCP cycle did not create its first durable seat")?;
    provider_gate.set_held(true);
    let first_work = run_fixture_mcp_work(runtime.clone(), project, first_seat, route.clone());
    tokio::pin!(first_work);
    tokio::select! {
        result = &mut first_work => {
            result?;
            return Err("single MCP work item finished before the held-response barrier".into());
        }
        result = wait_for_active_provider_responses(&provider_gate, 1) => result?,
    }
    let session_ids = mcp_counts::verify_stage(&runtime, "grow-1", None, 2).await?;
    print_mcp_stage(
        "grow-1",
        &provider_gate,
        &process_tree_usage(std::process::id())?,
    );
    provider_gate.set_held(false);
    first_work.await?;

    provider_gate.set_held(true);
    let growth = seats
        .iter()
        .copied()
        .map(|seat| run_fixture_mcp_work(runtime.clone(), project, seat, route.clone()));
    let growth = futures_util::future::join_all(growth);
    tokio::pin!(growth);
    tokio::select! {
        results = &mut growth => {
            for result in results { result?; }
            return Err("20-work-item MCP stage finished before the held-response barrier".into());
        }
        result = wait_for_active_provider_responses(&provider_gate, 20) => result?,
    }
    mcp_counts::verify_stage(&runtime, "grow-20", Some(&session_ids), 2).await?;
    print_mcp_stage(
        "grow-20",
        &provider_gate,
        &process_tree_usage(std::process::id())?,
    );
    provider_gate.set_held(false);
    for result in growth.await {
        result?;
    }
    verify_mcp_stage(&call_log, &start_marker, 21)?;

    let shrink_work = run_fixture_mcp_work(runtime.clone(), project, first_seat, route);
    provider_gate.set_held(true);
    tokio::pin!(shrink_work);
    tokio::select! {
        result = &mut shrink_work => {
            result?;
            return Err("shrink MCP work item finished before the held-response barrier".into());
        }
        result = wait_for_active_provider_responses(&provider_gate, 1) => result?,
    }
    mcp_counts::verify_stage(&runtime, "shrink-1", Some(&session_ids), 2).await?;
    print_mcp_stage(
        "shrink-1",
        &provider_gate,
        &process_tree_usage(std::process::id())?,
    );
    provider_gate.set_held(false);
    shrink_work.await?;
    verify_mcp_stage(&call_log, &start_marker, 22)?;
    Ok(session_ids)
}

async fn create_fixture_seats(
    runtime: &Runtime,
    project: ProjectId,
    count: usize,
) -> Result<Vec<SeatId>, Box<dyn Error>> {
    let mut seats = Vec::with_capacity(count);
    for index in 0..count {
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: format!("F6 MCP seat {index}"),
                role: "Builder".into(),
            })
            .await?;
        seats.push(seat);
    }
    Ok(seats)
}
