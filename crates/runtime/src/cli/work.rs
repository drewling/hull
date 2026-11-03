use super::{CliError, ROSTER_LIMIT, parse_id};
use crate::{Runtime, RuntimeCommand};
use hull_core::{
    Actor, AttemptId, ContentBlock, DeliveryPolicy, Message, MessageId, ProjectId, QueueItemId,
    Role, RunId, RunState, Scope, SeatId, SeatViewSnapshot, SourceRevision, TaskId,
    ViewAvailability,
};
use hull_providers::ProviderEffort;
use hull_store::{CreateWorkInput, QueueItemState};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};

#[cfg(test)]
#[path = "work_route_tests.rs"]
mod tests;

pub(super) async fn work_create(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    seat: Option<&str>,
    prompt: &str,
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
    let start_route = configured_work_route(runtime, data_dir).await?;
    let requested_seat = seat
        .map(|seat| parse_id::<SeatId>(seat, "seat"))
        .transpose()?;
    let (seat, seat_delivery_paused) = if start_route.is_some() {
        let seat = runtime
            .ensure_native_seat_for_start(crate::EnsureNativeSeatForStart {
                request_id: hull_core::CommandId::new(),
                project,
                candidate_seat: requested_seat.unwrap_or_else(SeatId::new),
                explicitly_selected_seat: requested_seat,
            })
            .await?
            .seat;
        let roster = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
        let seat_delivery_paused = !matches!(roster.availability, ViewAvailability::Available(()))
            || roster
                .seats
                .iter()
                .find(|candidate| candidate.seat == seat)
                .is_some_and(|candidate| {
                    !matches!(
                        &candidate.delivery.desired_policy,
                        ViewAvailability::Available(DeliveryPolicy::Automatic)
                    )
                });
        (seat, seat_delivery_paused)
    } else {
        let roster = runtime.seat_view_snapshot(project, ROSTER_LIMIT).await?;
        (queue_work_owner(&roster, requested_seat)?, false)
    };
    let title = task_title(prompt);
    let route_configured = start_route.is_some();
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: hull_core::CommandId::new(),
                task,
                scope,
                title: title.clone(),
                outcome: prompt.to_owned(),
                done_condition: "The requested work is complete and verified.".into(),
                first_obligation: obligation,
                owner: seat,
                source_revision: None,
            },
        })
        .await?;
    let start_result = if let Some(route) = start_route.filter(|_| !seat_delivery_paused) {
        Some(
            Box::pin(start_created_work(
                runtime,
                CreatedWorkContext {
                    project,
                    task,
                    obligation,
                    seat,
                    scope,
                },
                prompt,
                route,
            ))
            .await?,
        )
    } else {
        None
    };
    Ok(json!({
        "project": project,
        "task": task,
        "queue_item": obligation,
        "seat": seat,
        "title": title,
        "status": start_result.as_ref().map_or("queued", |(_, _, status)| *status),
        "run": start_result.as_ref().map(|(run, _, _)| run),
        "run_status": start_result.as_ref().map_or("not_started", |(_, state, _)| *state),
        "start_reason": start_result.is_none().then_some(if seat_delivery_paused && route_configured {
            "seat delivery is paused; work remains queued"
        } else {
            "no configured provider route; work remains queued"
        })
    }))
}

pub(super) async fn work_list(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let snapshot = runtime.snapshot(project).await?;
    let work_tasks = snapshot
        .tasks
        .into_iter()
        .filter(|task| !task.queue_items.is_empty())
        .collect::<Vec<_>>();
    let task_ids: Vec<_> = work_tasks.iter().map(|task| task.id).collect();
    let mut runs_by_task = HashMap::new();
    // Each batch is a coherent read, not a shared snapshot across batches.
    for batch in task_ids.chunks(10_000) {
        let run_records = runtime
            .latest_runs_for_tasks(project, batch.to_vec())
            .await?;
        for record in run_records {
            runs_by_task.insert(record.context.task, (record.context.run, record.state));
        }
    }
    let works = work_tasks
        .into_iter()
        .map(|task| {
            let status = task_status(task.queue_items.iter().map(|item| item.state.as_str()));
            let run = runs_by_task.get(&task.id);
            json!({
                "task": task.id,
                "title": task.title,
                "status": status,
                "run": run.map(|(run, _)| run),
                "run_status": run.map(|(_, state)| run_state_name(*state)),
                "queue_items": task.queue_items
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"project": project, "works": works}))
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
        Err(crate::RuntimeError::Store(hull_store::StoreError::WorkNotFound)) => {
            return Err(CliError("work was not found in this project".into()));
        }
        Err(error) => return Err(error.into()),
    };
    if work.obligations.is_empty() {
        return Err(CliError("work was not found in this project".into()));
    }
    let latest_run = runtime.latest_run_for_task(project, task).await?;
    let status = if let Some(pending) = work
        .obligations
        .iter()
        .find(|item| item.state == hull_store::QueueItemState::Pending)
    {
        if pending.blocked_reason.is_some() {
            "blocked"
        } else {
            "queued"
        }
    } else {
        task_status(work.obligations.iter().map(|item| match item.state {
            hull_store::QueueItemState::Completed => "completed",
            hull_store::QueueItemState::Cancelled => "cancelled",
            hull_store::QueueItemState::HandedOff => "handed_off",
            hull_store::QueueItemState::Pending => "pending",
        }))
    };
    Ok(json!({
        "project": project,
        "task": work.task,
        "scope": work.scope,
        "title": work.title,
        "outcome": work.outcome,
        "done_condition": work.done_condition,
        "revision": work.revision,
        "status": status,
        "run": latest_run.as_ref().map(|record| record.context.run),
        "run_status": latest_run.as_ref().map(|record| run_state_name(record.state)),
        "obligations": work.obligations,
        "evidence": work.evidence,
        "acceptance": work.acceptance
    }))
}

pub(super) async fn task_input(
    runtime: &Runtime,
    default_project: ProjectId,
    project: Option<&str>,
    task: &str,
) -> Result<Value, CliError> {
    let project = selected_project(runtime, default_project, project).await?;
    let task = parse_id::<TaskId>(task, "task")?;
    let input = runtime.task_execution_input(project, task).await?;
    Ok(json!({
        "project": project,
        "task": task,
        "messages": input.messages,
    }))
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
    if !matches!(snapshot.availability, ViewAvailability::Available(())) {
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
    obligation: QueueItemId,
    seat: SeatId,
    scope: Scope,
}

async fn start_created_work(
    runtime: &Runtime,
    work: CreatedWorkContext,
    prompt: &str,
    route: CliWorkRoute,
) -> Result<(RunId, &'static str, &'static str), CliError> {
    let CreatedWorkContext {
        project,
        task,
        obligation,
        seat,
        scope,
    } = work;
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: prompt.to_owned(),
        }],
    );
    let input = runtime
        .write_work_execution_input_artifact(project, task, vec![message.clone()])
        .await?;
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: hull_core::CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input,
        })
        .await?;
    let run = RunId::new();
    let receipt = runtime
        .submit(RuntimeCommand::Generate {
            command_id: hull_core::CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope,
            owner: seat,
            route: route.route,
            route_source: route.source,
            messages: vec![message],
            max_output_tokens: route.max_output_tokens,
            effort: route.effort,
        })
        .await
        .map_err(|error| {
            CliError(format!(
                "Could not confirm whether work {task} started (run {run}). Check `hull work status {task}` before trying again: {error}"
            ))
        })?;
    if receipt.task != Some(task) {
        return Err(CliError(format!(
            "work {task} was created, but Runtime did not confirm its provider run"
        )));
    }
    let run_record = runtime.run_record(project, run).await?;
    let Some(run_record) = run_record else {
        return Ok((run, "unknown", "queued"));
    };
    let state = run_state_name(run_record.state);
    let status = if run_record.state == RunState::Completed {
        let holder = format!("hull-cli-work-completion:{run}");
        let expires_at = hull_core::Timestamp::from_utc(
            hull_core::Timestamp::now().as_utc() + chrono::Duration::minutes(5),
        );
        let lease = match runtime
            .acquire_owner(project, seat, holder.clone(), expires_at)
            .await
        {
            Ok(lease) => lease,
            Err(crate::RuntimeError::Store(hull_store::StoreError::StaleFence)) => {
                return Ok((run, state, "queued"));
            }
            Err(error) => return Err(error.into()),
        };
        let completion =
            complete_created_work(runtime, project, task, obligation, seat, run, lease.fence).await;
        let release = runtime.release_owner(project, lease.fence, holder).await;
        match (completion, release) {
            (Err(error), _) => return Err(error),
            (Ok(_), Err(error)) => return Err(error.into()),
            (Ok(status), Ok(())) => status,
        }
    } else {
        "queued"
    };
    Ok((run, state, status))
}

async fn complete_created_work(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    obligation: QueueItemId,
    seat: SeatId,
    run: RunId,
    fence: hull_core::OwnerFence,
) -> Result<&'static str, CliError> {
    let snapshot = runtime.work_snapshot(project, task, 500).await?;
    if snapshot.task != task || snapshot.scope.project() != project {
        return Err(CliError(format!(
            "run {run} completed, but work {task} could not be verified; check `hull work status {task}`"
        )));
    }
    let Some(item) = snapshot
        .obligations
        .iter()
        .find(|item| item.id == obligation)
    else {
        return Err(CliError(format!(
            "run {run} completed, but its work assignment was not found; check `hull work status {task}`"
        )));
    };
    if item.state == QueueItemState::Completed {
        return Ok("completed");
    }
    if snapshot.obligations.len() != 1
        || item.state != QueueItemState::Pending
        || item.owner != seat
        || item.blocked_reason.is_some()
        || fence.seat != seat
    {
        return Ok(work_obligations_status(&snapshot.obligations));
    }

    let (_, _, evidence) =
        super::transcript::pipe_assistant_transcript(runtime, project, run).await?;
    runtime
        .submit(RuntimeCommand::CompleteWorkWithEvidence {
            command_id: hull_core::CommandId::new(),
            project,
            task,
            item: obligation,
            expected_work_revision: snapshot.revision,
            fence,
            evidence: vec![evidence],
        })
        .await
        .map_err(|error| {
            CliError(format!(
                "run {run} completed, but work {task} completion could not be confirmed; check `hull work status {task}`: {error}"
            ))
        })?;

    let completed = runtime.work_snapshot(project, task, 500).await?;
    Ok(work_obligations_status(&completed.obligations))
}

fn work_obligations_status(obligations: &[hull_store::WorkObligationRecord]) -> &'static str {
    if obligations
        .iter()
        .any(|item| item.state == QueueItemState::Pending && item.blocked_reason.is_some())
    {
        return "blocked";
    }
    task_status(obligations.iter().map(|item| match item.state {
        QueueItemState::Completed => "completed",
        QueueItemState::Cancelled => "cancelled",
        QueueItemState::HandedOff => "handed_off",
        QueueItemState::Pending => "pending",
    }))
}

struct CliWorkRoute {
    route: hull_providers::RouteId,
    source: SourceRevision,
    effort: Option<ProviderEffort>,
    max_output_tokens: Option<u32>,
}

async fn configured_work_route(
    runtime: &Runtime,
    data_dir: &Path,
) -> Result<Option<CliWorkRoute>, CliError> {
    let data_dir = data_dir.to_path_buf();
    let config = runtime
        .blocking_call(move || Ok(crate::load_host_provider_routes(&data_dir)))
        .await?
        .map_err(|error| CliError(format!("load host provider routes: {error}")))?;
    let Some(route) = config.default_route else {
        return Ok(None);
    };
    let Some(summary) = config
        .route_summaries
        .iter()
        .find(|summary| summary.id == route)
    else {
        return Ok(None);
    };
    if !summary.has_credential_metadata {
        return Ok(None);
    }
    let Some(source) = config.route_source else {
        return Ok(None);
    };
    let defaults = config
        .request_defaults
        .iter()
        .find(|(configured, _)| configured == &route)
        .map(|(_, defaults)| *defaults)
        .unwrap_or_default();
    Ok(Some(CliWorkRoute {
        route,
        source,
        effort: defaults.effort,
        max_output_tokens: defaults.max_output_tokens,
    }))
}

fn run_state_name(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Interrupted => "interrupted",
        RunState::Blocked => "blocked",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Uncertain => "uncertain",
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

fn task_status<'a>(states: impl Iterator<Item = &'a str>) -> &'static str {
    let states = states.collect::<Vec<_>>();
    if states.is_empty() {
        "unknown"
    } else if states.contains(&"pending") {
        "queued"
    } else if states.contains(&"handed_off") {
        "handed_off"
    } else if states.contains(&"cancelled") {
        "cancelled"
    } else {
        "completed"
    }
}
