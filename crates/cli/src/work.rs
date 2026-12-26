use super::{CliError, ROSTER_LIMIT, parse_id};
use hull_core::{
    Actor, Message, ProjectId, Role, RunId, RunState, Scope, SeatId, SeatViewSnapshot, TaskId,
};
use hull_core::{CreateWorkInput, TaskState};
use hull_runtime::{Runtime, SeatModelRouteStatus, SeatModelUnavailableReason};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};

#[cfg(test)]
mod tests;

pub(super) async fn work_create(
    runtime: &Runtime,
    project: ProjectId,
    seat: Option<&str>,
    prompt: &str,
    detach: bool,
    artifact_root: &Path,
) -> Result<Value, CliError> {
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
    let settings = super::load_host_routes(data_dir).await?.settings();
    let ensure = |candidate_seat| {
        runtime.ensure_native_seat_for_start(hull_runtime::EnsureNativeSeatForStart {
            project,
            candidate_seat,
            explicitly_selected_seat: requested_seat,
        })
    };
    let nothing_signed_in = "no configured provider route; work remains queued";
    // With nothing signed in, a Hull with no chosen seat gains none.
    let picked = match requested_seat {
        Some(seat) => Some(seat),
        None if settings.first_usable_route().is_some() => Some(ensure(SeatId::new()).await?),
        None => None,
    };
    let mut queued_reason = match picked {
        Some(seat) => match runtime
            .seat_model_selection(project, seat)
            .await?
            .current_route
        {
            SeatModelRouteStatus::Configured { route_id, .. }
                if settings
                    .route_summaries
                    .iter()
                    .any(|route| route.id == route_id && route.can_run()) =>
            {
                None
            }
            SeatModelRouteStatus::Unavailable {
                reason: SeatModelUnavailableReason::NoModel,
            } => Some(nothing_signed_in),
            _ => Some("the selected seat route is unavailable; work remains queued"),
        },
        None => Some(nothing_signed_in),
    };
    let start = queued_reason.is_none();
    let seat = match picked {
        Some(seat) if start => ensure(seat).await?,
        Some(seat) if requested_seat.is_none() => seat,
        _ => {
            let roster = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
            queue_work_owner(&roster, requested_seat)?
        }
    };
    let title = task_title(prompt);
    let task = TaskId::new();
    let message = Message::from_text(Role::User, prompt.to_owned());
    runtime
        .create_user_requested_work(CreateWorkInput {
            task,
            scope,
            title: title.clone(),
            outcome: prompt.to_owned(),
            done_condition: None,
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
    let start_result = match start {
        // The running app owns the run; its result lands on the work for `work status`.
        true if detach => {
            let (runtime, run) = (runtime.clone(), created.run);
            tokio::spawn(async move {
                let started = start_created_work(&runtime, created, message);
                if let Err(error) = Box::pin(started).await {
                    // A failed run already carries its error. Only block work that never ended.
                    if let Ok(Some((_, RunState::Failed))) =
                        runtime.work_run_status(project, run).await
                    {
                        return;
                    }
                    let reason = format!("Could not run this work: {error}");
                    if let Err(error) = runtime.block_work(project, task, seat, reason).await {
                        tracing::warn!(%error, "could not record a detached work failure");
                    }
                }
            });
            Some((run, "starting", "queued"))
        }
        true => Some(Box::pin(start_created_work(runtime, created, message)).await?),
        false => None,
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
    project: ProjectId,
    after: Option<&str>,
) -> Result<Value, CliError> {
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
                "run_status": run.map(|(_, state)| state.as_str()),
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
    project: ProjectId,
    task: &str,
) -> Result<Value, CliError> {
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
    let mut blocked_reason = work.blocked_reason;
    if blocked_reason.is_none()
        && work.state == TaskState::Cancelled
        && work.cancellation.is_none()
        && let Some((run, RunState::Failed)) = latest_run
    {
        blocked_reason = runtime
            .run_record(Some(project), run)
            .await?
            .and_then(|record| record.error)
            .map(|error| format!("Could not run this work: {error}"));
    }
    let status = if blocked_reason.is_some() {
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
        "run_status": latest_run.as_ref().map(|(_, state)| state.as_str()),
        "owner": work.owner,
        "blocked_reason": blocked_reason,
        "evidence": work.evidence,
        "accepted_at": work.accepted_at,
        "result": result,
        "cancel_reason": work.cancellation.as_ref().filter(|record| record.current).map(|record| &record.reason),
    }))
}

pub(super) async fn work_accept(
    runtime: &Runtime,
    project: ProjectId,
    task: &str,
) -> Result<Value, CliError> {
    let task_id = parse_id::<TaskId>(task, "task")?;
    runtime.work_snapshot(project, task_id, 32).await?;
    runtime.accept_task(task_id, Actor::User).await?;
    work_status(runtime, project, task).await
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
            route: None,
            effort: None,
            max_output_tokens: None,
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
    let state = run_state.as_str();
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
        super::transcript::pipe_assistant_transcript(runtime, project, &[run]).await?;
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

fn task_title(prompt: &str) -> String {
    let first_line = prompt.lines().next().unwrap_or(prompt).trim();
    let mut title = first_line.chars().take(96).collect::<String>();
    if prompt.lines().count() > 1 || first_line.chars().count() > 96 {
        title.push('…');
    }
    title
}
