use super::{CliError, ROSTER_LIMIT, parse_id};
use hull_core::{
    Actor, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, Scope, SeatId,
    SeatViewSnapshot, TaskId,
};
use hull_core::{CreateWorkInput, TaskState};
use hull_runtime::{
    ProviderEffort, RouteId, Runtime, SeatModelRouteStatus, SeatModelUnavailableReason,
};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};

#[cfg(test)]
mod tests;

pub(super) async fn work_create(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    seat: Option<&str>,
    prompt: &str,
    detach: bool,
    artifact_root: &Path,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let scope = Scope::new(project, None, None).map_err(|error| CliError(error.to_string()))?;
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err(CliError("work prompt must not be empty".into()));
    }
    let data_dir = artifact_root
        .parent()
        .ok_or_else(|| CliError("artifact directory has no data directory".into()))?;
    let requested_seat = seat
        .map(|seat| parse_id::<SeatId>(seat, "seat"))
        .transpose()?;
    let (start_route, mut queued_reason) = if let Some(seat) = requested_seat {
        let selection = runtime.seat_model_selection(project, seat).await?;
        let route_status = Some(&selection.current_route);
        let no_host_default = matches!(
            route_status,
            Some(SeatModelRouteStatus::Unavailable {
                reason: SeatModelUnavailableReason::NoHostDefault
            })
        );
        let selected_route = match route_status {
            Some(SeatModelRouteStatus::Configured { route_id, .. }) => Some(route_id.clone()),
            Some(SeatModelRouteStatus::Unavailable { .. }) | None => None,
        };
        let route = match selected_route {
            Some(route) => configured_work_route(data_dir, Some(route)).await?,
            None => None,
        };
        let reason = route.is_none().then_some(if no_host_default {
            "no configured provider route; work remains queued"
        } else {
            "the selected seat route is unavailable; work remains queued without host-default fallback"
        });
        (route, reason)
    } else {
        let route = configured_work_route(data_dir, None).await?;
        let reason = route
            .is_none()
            .then_some("no configured provider route; work remains queued");
        (route, reason)
    };
    let seat = if start_route.is_some() {
        runtime
            .ensure_native_seat_for_start(hull_runtime::EnsureNativeSeatForStart {
                project,
                candidate_seat: requested_seat.unwrap_or_else(SeatId::new),
                explicitly_selected_seat: requested_seat,
            })
            .await?
    } else {
        let roster = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
        queue_work_owner(&roster, requested_seat)?
    };
    let title = task_title(prompt);
    let task = TaskId::new();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: prompt.to_owned(),
        }],
    );
    runtime
        .create_work(CreateWorkInput {
            task,
            scope,
            title: title.clone(),
            outcome: prompt.to_owned(),
            done_condition: "The requested work is complete and verified.".into(),
            owner: seat,
            input: vec![message.clone()],
        })
        .await?;
    let created = CreatedWorkContext {
        project,
        task,
        seat,
        scope,
        run: RunId::new(),
    };
    let use_seat_model = requested_seat.is_some();
    let start_result = match start_route {
        // The running app owns the run; its result lands on the work for `work status`.
        Some(route) if detach => {
            let (runtime, run) = (runtime.clone(), created.run);
            tokio::spawn(async move {
                let started = start_created_work(&runtime, created, message, route, use_seat_model);
                if let Err(error) = Box::pin(started).await {
                    // `work status` reports the work blocked with this error.
                    let reason = format!("Could not run this work: {error}");
                    if let Err(error) = runtime.block_work(project, task, seat, reason).await {
                        tracing::warn!(%error, "could not record a detached work failure");
                    }
                }
            });
            Some((run, "starting", "queued"))
        }
        Some(route) => Some(
            Box::pin(start_created_work(
                runtime,
                created,
                message,
                route,
                use_seat_model,
            ))
            .await?,
        ),
        None => None,
    };
    let mut status = start_result
        .as_ref()
        .map_or("queued", |(_, _, status)| *status);
    if detach && start_result.is_none() {
        let reason = "No provider route is available to run this work.";
        runtime
            .block_work(project, task, seat, reason.into())
            .await?;
        queued_reason = Some(reason);
        status = "blocked";
    }
    Ok(json!({
        "project": project,
        "task": task,
        "seat": seat,
        "title": title,
        "status": status,
        "run": start_result.as_ref().map(|(run, _, _)| run),
        "run_status": start_result.as_ref().map_or("not_started", |(_, state, _)| *state),
        "start_reason": queued_reason
    }))
}

pub(super) async fn work_list(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    after: Option<&str>,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let after = after
        .map(|value| parse_id::<TaskId>(value, "task"))
        .transpose()?;
    let page = runtime.project_work_page(project, after, 500).await?;
    let work_tasks = page
        .items
        .into_iter()
        .filter(|task| task.state == TaskState::Pending)
        .collect::<Vec<_>>();
    let task_ids: Vec<_> = work_tasks.iter().map(|task| task.task).collect();
    let mut runs_by_task = HashMap::new();
    if !task_ids.is_empty() {
        // Run states are a separate bounded read and may change after the work page.
        for (task, run, state) in runtime.latest_runs_for_tasks(project, task_ids).await? {
            runs_by_task.insert(task, (run, state));
        }
    }
    let works = work_tasks
        .into_iter()
        .map(|task| {
            let run = runs_by_task.get(&task.task);
            json!({
                "task": task.task,
                "title": task.title,
                "status": task_state_name(task.state),
                "run": run.map(|(run, _)| run),
                "run_status": run.map(|(_, state)| run_state_name(*state)),
                "owner": task.owner
            })
        })
        .collect::<Vec<_>>();
    let continuation = page.next_after.map(|next| {
        format!(
            "More work exists. Continue with: hull work list --project {project} --after {next}"
        )
    });
    Ok(
        json!({"project": project, "works": works, "next_after": page.next_after,
        "total_count": page.total_count, "pending_count": page.pending_count, "continuation": continuation,
        "pagination": "Pages are live; concurrent changes may alter later pages."}),
    )
}

pub(super) async fn work_status(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    task: &str,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let task = parse_id::<TaskId>(task, "task")?;
    let work = match runtime.work_snapshot(project, task, 500).await {
        Ok(work) => work,
        Err(error)
            if error.store_error_kind()
                == Some(hull_runtime::RuntimeStoreErrorKind::WorkNotFound) =>
        {
            return Err(CliError("work was not found in this project".into()));
        }
        Err(error) => return Err(error.into()),
    };
    let latest_run = runtime.latest_run_for_task(project, task).await?;
    let status = if work.blocked_reason.is_some() {
        "blocked"
    } else {
        task_state_name(work.state)
    };
    let result = if let Some(result) = work.completion.as_ref().filter(|outcome| outcome.current) {
        Some(result.result.clone())
    } else if work.state == TaskState::Completed {
        let prefix = format!("{project}/work-evidence/");
        let evidence = work.evidence.iter().find_map(|record| {
            record
                .artifact
                .path
                .as_str()
                .starts_with(&prefix)
                .then(|| record.artifact.clone())
        });
        match evidence {
            Some(evidence) => Some(
                runtime
                    .work_evidence_artifact_text(project, evidence)
                    .await?
                    .1,
            ),
            None => None,
        }
    } else {
        None
    };
    Ok(json!({
        "project": project,
        "task": work.task,
        "scope": work.scope,
        "title": work.title,
        "outcome": work.outcome,
        "done_condition": work.done_condition,
        "status": status,
        "run": latest_run.as_ref().map(|(run, _)| run),
        "run_status": latest_run.as_ref().map(|(_, state)| run_state_name(*state)),
        "owner": work.owner,
        "blocked_reason": work.blocked_reason,
        "evidence": work.evidence,
        "accepted_at": work.accepted_at,
        "result": result,
        "cancel_reason": work.cancellation.as_ref().filter(|record| record.current).map(|record| &record.reason),
    }))
}

pub(super) async fn work_accept(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    task: &str,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let task_id = parse_id::<TaskId>(task, "task")?;
    runtime.work_snapshot(project, task_id, 32).await?;
    runtime.accept_task(task_id, Actor::User).await?;
    work_status(runtime, project, None, task).await
}

async fn selected_project(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
) -> Result<ProjectId, CliError> {
    let project = project
        .map(|id| parse_id::<ProjectId>(id, "project"))
        .transpose()?
        .unwrap_or(default_project);
    runtime.project_roster(project, 1).await?;
    Ok(project)
}

fn queue_work_owner(
    snapshot: &SeatViewSnapshot,
    requested: Option<SeatId>,
) -> Result<SeatId, CliError> {
    if !matches!(snapshot.availability, Ok(())) {
        return Err(CliError(
            "seat availability is unknown; try again later".into(),
        ));
    }
    if let Some(requested) = requested {
        return snapshot
            .seats
            .iter()
            .any(|seat| seat.seat == requested)
            .then_some(requested)
            .ok_or_else(|| CliError("that seat is not in this project".into()));
    }
    snapshot
        .seats
        .first()
        .map(|seat| seat.seat)
        .ok_or_else(|| CliError("this project has no seat to own queued work".into()))
}

struct CreatedWorkContext {
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    scope: Scope,
    run: RunId,
}

async fn start_created_work(
    runtime: &Runtime,
    work: CreatedWorkContext,
    message: Message,
    route: CliWorkRoute,
    use_seat_model_selection: bool,
) -> Result<(RunId, &'static str, &'static str), CliError> {
    let CreatedWorkContext {
        project,
        task,
        seat,
        scope,
        run,
    } = work;
    let progress = super::seat_send::skill_install_progress(runtime, run)?;
    let generation = runtime
        .run_work_turn(hull_runtime::WorkTurn {
            run,
            work: (scope, task),
            owner: seat,
            message,
            route: (!use_seat_model_selection).then_some(route.route),
            effort: route.effort,
            max_output_tokens: route.max_output_tokens,
        })
        .await;
    progress.abort();
    generation.map_err(|error| {
        CliError(format!(
            "Work {task} returned an error (run {run}): {error}"
        ))
    })?;
    let Some((run_task, run_state)) = runtime.work_run_status(project, run).await? else {
        return Ok((run, "unknown", "queued"));
    };
    if run_task != Some(task) {
        return Err(CliError(format!(
            "work {task} did not match provider run {run}"
        )));
    }
    let state = run_state_name(run_state);
    let status = if run_state == RunState::Completed {
        complete_created_work(runtime, project, task, seat, run).await?
    } else {
        "queued"
    };
    Ok((run, state, status))
}

async fn complete_created_work(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
    run: RunId,
) -> Result<&'static str, CliError> {
    let snapshot = runtime.work_snapshot(project, task, 500).await?;
    if snapshot.task != task || snapshot.scope.project() != project {
        return Err(CliError(format!(
            "work {task} did not match the result of run {run}"
        )));
    }
    if snapshot.state == TaskState::Completed {
        return Ok("completed");
    }
    if snapshot.state != TaskState::Pending
        || snapshot.owner != seat
        || snapshot.blocked_reason.is_some()
    {
        return Ok(if snapshot.blocked_reason.is_some() {
            "blocked"
        } else {
            task_state_name(snapshot.state)
        });
    }

    let (_, _, message) =
        super::transcript::pipe_assistant_transcript(runtime, project, run).await?;
    let evidence = runtime
        .write_work_evidence_artifact(project, run, &message)
        .await?;
    runtime
        .complete_work_with_evidence(project, task, seat, vec![evidence])
        .await
        .map_err(|error| {
            CliError(format!(
                "Could not complete work {task} (run {run}): {error}"
            ))
        })?;

    let completed = runtime.work_snapshot(project, task, 500).await?;
    Ok(task_state_name(completed.state))
}

fn task_state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Completed => "completed",
        TaskState::Cancelled => "cancelled",
        TaskState::Pending => "queued",
    }
}

struct CliWorkRoute {
    route: hull_runtime::RouteId,
    effort: Option<ProviderEffort>,
    max_output_tokens: Option<u32>,
}

async fn configured_work_route(
    data_dir: &Path,
    selected_route: Option<RouteId>,
) -> Result<Option<CliWorkRoute>, CliError> {
    let config = super::load_host_routes(data_dir).await?;
    let Some(route) = selected_route.or(config.default_route) else {
        return Ok(None);
    };
    let Some(summary) = config
        .route_summaries
        .iter()
        .find(|summary| summary.id == route)
    else {
        return Ok(None);
    };
    if !summary.has_credential_metadata && !summary.allows_keyless {
        return Ok(None);
    }
    let defaults = config
        .request_defaults
        .iter()
        .find(|(configured, _)| configured == &route)
        .map(|(_, defaults)| defaults.clone())
        .unwrap_or_default();
    Ok(Some(CliWorkRoute {
        route,
        effort: defaults.effort,
        max_output_tokens: defaults.max_output_tokens,
    }))
}

fn run_state_name(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Interrupted => "interrupted",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
    }
}

fn task_title(prompt: &str) -> String {
    let first_line = prompt.lines().next().unwrap_or(prompt).trim();
    let mut title = first_line.chars().take(96).collect::<String>();
    if prompt.lines().count() > 1 || first_line.chars().count() > 96 {
        title.push('…');
    }
    title
}
