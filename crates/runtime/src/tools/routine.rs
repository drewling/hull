use crate::runtime_error::RuntimeStoreFailure;
use crate::{ContentBlock, Runtime, RuntimeError, ToolExecutionContext, ToolOutcome};
use hull_core::{
    CreateRoutineInput, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
    OccurrenceDisposition, PausedRange, PinnedRoutineWork, Recurrence, RoutineDefinition,
    RoutineId, RoutineLastRunState, RoutineListItem, RoutineListPage, RoutineRevision, Scope,
    SeatId, Timestamp, ValidatedZone,
};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRoutineArguments {
    title: String,
    instruction: String,
    target: String,
    schedule_kind: String,
    at: Option<String>,
    time: Option<String>,
    timezone: Option<String>,
    weekdays: Option<Vec<i8>>,
    day_of_month: Option<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateOwnRoutineArguments {
    title: String,
    instruction: String,
    at: String,
}

const ROUTINE_LIST_PAGE_SIZE: usize = 25;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListOwnRoutinesArguments {
    offset: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadRoutineStatusArguments {
    routine_id: RoutineId,
}

pub(crate) async fn read_routine_status(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) =
        serde_json::from_value::<ReadRoutineStatusArguments>(call.arguments().clone())
    else {
        return ToolOutcome::Error {
            code: "invalid_routine_status".into(),
            message: "routine status requires one routine ID".into(),
        };
    };
    let Some(project) = context.run.project() else {
        return super::no_project();
    };
    let routine = match read_routine(runtime, project, arguments.routine_id).await {
        Ok(Some(routine)) => routine,
        Ok(None) => {
            return ToolOutcome::Error {
                code: "routine_not_found".into(),
                message: "No routine in this project matches that ID.".into(),
            };
        }
        Err(error) => return super::tool_error("routine_read_failed", error.to_string()),
    };
    let occurrence = match runtime
        .store_call(move |store| store.latest_routine_occurrence(project, arguments.routine_id))
        .await
    {
        Ok(occurrence) => occurrence,
        Err(error) => return super::tool_error("routine_read_failed", error.to_string()),
    };
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: format_routine_status(routine, occurrence),
        }],
    }
}

fn format_routine_status(
    item: RoutineListItem,
    occurrence: Option<hull_core::Occurrence>,
) -> String {
    if item.deleted_at.is_some() {
        return format!(
            "Routine {} is canceled. No further scheduled runs will be admitted.",
            item.definition.id
        );
    }
    let Some(occurrence) = occurrence else {
        let next = item
            .definition
            .next_due
            .as_ref()
            .map_or_else(|| "not scheduled".to_owned(), next_run_label);
        return format!(
            "Routine {} is scheduled. Next run: {next}.",
            item.definition.id
        );
    };
    let state = match occurrence.disposition {
        OccurrenceDisposition::Pending => "scheduled".to_owned(),
        OccurrenceDisposition::Running => "started".to_owned(),
        OccurrenceDisposition::Completed => "completed".to_owned(),
        OccurrenceDisposition::Cancelled => "canceled".to_owned(),
        OccurrenceDisposition::Interrupted => "interrupted".to_owned(),
        OccurrenceDisposition::Failed { reason } => format!("failed ({reason:?})"),
    };
    let task = occurrence
        .task
        .map_or_else(String::new, |task| format!(" Task ID: {task}."));
    let detail = if occurrence.disposition == OccurrenceDisposition::Completed {
        " Use project.read_work_outcome with this task ID to inspect its declared result."
    } else {
        ""
    };
    format!(
        "Routine {} occurrence {} is {state}.{task}{detail}",
        item.definition.id, occurrence.id
    )
}

pub(crate) async fn list_own_routines(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) =
        serde_json::from_value::<ListOwnRoutinesArguments>(call.arguments().clone())
    else {
        return ToolOutcome::Error {
            code: "invalid_routine_list".into(),
            message: "routine listing accepts only a nonnegative page offset".into(),
        };
    };
    let Some(project) = context.run.project() else {
        return super::no_project();
    };
    let offset = arguments.offset.unwrap_or(0);
    // This turn is already admitted; read the Store directly so Drain cannot fail the read.
    let page = runtime
        .store_call(move |store| store.list_routines(project, offset, ROUTINE_LIST_PAGE_SIZE))
        .await;
    match page {
        Ok(page) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format_own_routines(page, context.run.owner),
            }],
        },
        Err(_) => ToolOutcome::Error {
            code: "routine_list_failed".into(),
            message: "Could not load routines for this seat.".into(),
        },
    }
}

fn format_own_routines(page: RoutineListPage, seat: SeatId) -> String {
    let routines = page
        .routines
        .into_iter()
        .filter(|item| item.deleted_at.is_none() && item.definition.target == seat)
        .map(format_routine_item)
        .collect::<Vec<_>>();
    let mut response = if routines.is_empty() {
        "No saved routines targeted to your seat appear on this page.".to_owned()
    } else {
        format!("Routines targeted to your seat:\n{}", routines.join("\n"))
    };
    if let Some(next_offset) = page.next_offset {
        response.push_str("\nMore entries may be available. Continue with offset ");
        response.push_str(&next_offset.to_string());
        response.push('.');
    }
    response
}

fn format_routine_item(item: RoutineListItem) -> String {
    let definition = item.definition;
    let mut chars = definition.work.outcome.chars();
    let title = chars.by_ref().take(160).collect::<String>();
    let title = if chars.next().is_some() {
        format!("{title}…")
    } else {
        title
    };
    let state = if definition.enabled {
        "enabled"
    } else {
        "paused"
    };
    let next_run = definition
        .next_due
        .as_ref()
        .map_or_else(|| "not scheduled".to_owned(), next_run_label);
    let last_run = item.last_run.map_or_else(
        || "none".to_owned(),
        |last_run| {
            let state = match last_run.state {
                RoutineLastRunState::Ok => "completed",
                RoutineLastRunState::Failed => "failed",
            };
            format!("{state} at {} UTC", last_run.at.as_utc())
        },
    );
    format!(
        "- {title} (ID: {}) | {state} | {} | next run: {next_run} | last run: {last_run}",
        definition.id,
        recurrence_label(&definition.recurrence)
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelOwnRoutineArguments {
    routine_id: RoutineId,
}

pub(crate) async fn cancel_own_routine(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) =
        serde_json::from_value::<CancelOwnRoutineArguments>(call.arguments().clone())
    else {
        return ToolOutcome::Error {
            code: "invalid_routine_cancellation".into(),
            message: "routine cancellation requires one routine ID".into(),
        };
    };
    let Some(project) = context.run.project() else {
        return super::no_project();
    };
    let seat = context.run.owner;
    let item = match read_routine(runtime, project, arguments.routine_id).await {
        Ok(Some(item)) if item.definition.target == seat => item,
        Ok(_) => return own_routine_not_found(),
        Err(_) => {
            return ToolOutcome::Error {
                code: "routine_read_failed".into(),
                message: "Could not load the routine.".into(),
            };
        }
    };
    if item.deleted_at.is_some() {
        return cancelled_routine(arguments.routine_id, true);
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let input = hull_core::DeleteOwnRoutineInput {
        project,
        seat,
        run: context.run.run,
        routine: arguments.routine_id,
    };
    match runtime.delete_own_routine(input).await {
        Ok(()) => cancelled_routine(arguments.routine_id, false),
        Err(crate::RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Routine(hull_store::RoutineErrorKind::NotFound)))) => {
            own_routine_not_found()
        }
        Err(crate::RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Command(hull_store::CommandErrorKind::RevisionConflict)))) => {
            ToolOutcome::Error {
                code: "routine_changed".into(),
                message: "routine changed before cancellation; no change was applied; list your routines and retry".into(),
            }
        }
        Err(error) => super::tool_error("routine_cancellation_failed", error.to_string()),
    }
}

/// Reads one routine through the Store; the calling turn is already admitted.
async fn read_routine(
    runtime: &Runtime,
    project: hull_core::ProjectId,
    routine: RoutineId,
) -> Result<Option<RoutineListItem>, RuntimeError> {
    runtime
        .store_call(move |store| store.routine(project, routine))
        .await
}

fn own_routine_not_found() -> ToolOutcome {
    ToolOutcome::Error {
        code: "routine_not_found_or_not_owned".into(),
        message: "no routine targeted to your seat matches that ID; no change was made".into(),
    }
}

fn cancelled_routine(routine: RoutineId, already_cancelled: bool) -> ToolOutcome {
    let status = if already_cancelled {
        "was already canceled"
    } else {
        "is canceled"
    };
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: format!(
                "Routine {routine} {status}. No further scheduled runs will be admitted. Work already admitted or running is not interrupted."
            ),
        }],
    }
}

pub(crate) async fn create_routine(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) = serde_json::from_value::<CreateRoutineArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if arguments.title.trim().is_empty() || arguments.instruction.trim().is_empty() {
        return invalid_arguments();
    }
    let Some(project) = context.run.project() else {
        return super::no_project();
    };
    let target = match resolve_routine_target(runtime, project, &arguments.target).await {
        Ok(Some(target)) => target,
        Ok(None) => {
            return ToolOutcome::Error {
                code: "routine_target_not_found".into(),
                message: "No seat in this project matches that routine target. Use project.list_seats to get a target seat name or ID.".into(),
            };
        }
        Err(error) => return super::tool_error("routine_target_lookup_failed", error.to_string()),
    };
    let Some(recurrence) = recurrence(&arguments) else {
        return invalid_arguments();
    };
    let Ok(scope) = Scope::new(project, None, None) else {
        return invalid_arguments();
    };
    let routine = RoutineId::from_uuid(call.id().as_uuid());
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope,
        target,
        work: PinnedRoutineWork {
            outcome: arguments.title,
            done_condition: "The routine's requested work is complete and verified.".into(),
            instruction: arguments.instruction,
        },
        recurrence,
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::<PausedRange>::new(),
        next_due: None,
    };
    let input = CreateRoutineInput {
        scheduled_at: Timestamp::now(),
        definition,
    };
    match runtime
        .create_routine_for_run_owner(input, context.run.run, context.run.owner)
        .await
    {
        Ok(()) => confirm_created_routine(runtime, project, routine, None).await,
        Err(error) => super::tool_error("routine_creation_failed", error.to_string()),
    }
}

pub(crate) async fn resolve_routine_target(
    runtime: &Runtime,
    project: hull_core::ProjectId,
    target: &str,
) -> Result<Option<SeatId>, RuntimeError> {
    let target = target.trim().to_owned();
    if target.is_empty() {
        return Ok(None);
    }
    if let Ok(seat) = serde_json::from_value::<SeatId>(serde_json::Value::String(target.clone())) {
        let belongs_to_project = runtime
            .store_call(move |store| store.seat_project(seat))
            .await?
            == Some(project);
        return Ok(belongs_to_project.then_some(seat));
    }
    runtime
        .store_call(move |store| store.unique_project_seat(project, &target))
        .await
}

pub(crate) async fn create_own_routine(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let Ok(arguments) =
        serde_json::from_value::<CreateOwnRoutineArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if arguments.title.trim().is_empty() || arguments.instruction.trim().is_empty() {
        return invalid_arguments();
    }
    let Ok(at) = serde_json::from_value::<Timestamp>(serde_json::Value::String(arguments.at))
    else {
        return invalid_arguments();
    };
    let Some(project) = context.run.project() else {
        return super::no_project();
    };
    let seat = context.run.owner;
    let Ok(scope) = Scope::new(project, None, None) else {
        return invalid_arguments();
    };
    let routine = RoutineId::from_uuid(call.id().as_uuid());
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope,
        target: seat,
        work: PinnedRoutineWork {
            outcome: arguments.title,
            done_condition: "The routine's requested work is complete and verified.".into(),
            instruction: arguments.instruction,
        },
        recurrence: Recurrence::OneOff { at },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::<PausedRange>::new(),
        next_due: None,
    };
    let input = CreateRoutineInput {
        scheduled_at: Timestamp::now(),
        definition,
    };
    match runtime
        .create_routine_for_run_owner(input, context.run.run, context.run.owner)
        .await
    {
        Ok(()) => confirm_created_routine(runtime, project, routine, Some(seat)).await,
        Err(error) => super::tool_error("routine_creation_failed", error.to_string()),
    }
}

async fn confirm_created_routine(
    runtime: &Runtime,
    project: hull_core::ProjectId,
    routine: RoutineId,
    expected_target: Option<SeatId>,
) -> ToolOutcome {
    let Ok(Some(item)) = read_routine(runtime, project, routine).await else {
        return created_without_readback(routine, project);
    };
    if item.deleted_at.is_some()
        || item.definition.id != routine
        || item.definition.scope.project() != project
        || expected_target.is_some_and(|seat| item.definition.target != seat)
    {
        return created_without_readback(routine, project);
    }
    let target = item.definition.target;
    let target_name = runtime
        .store_call(move |store| store.seat_label(target))
        .await
        .ok()
        .flatten()
        .map_or_else(|| "unavailable".to_owned(), |(name, _)| name);
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: persisted_confirmation(project, &item.definition, &target_name),
        }],
    }
}

fn created_without_readback(routine: RoutineId, project: hull_core::ProjectId) -> ToolOutcome {
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: format!(
                "Routine creation succeeded (routine ID {routine}, project {project}), but its saved details could not be reloaded. Do not create another routine. Tell the user the routine was created and ask them to verify its target, schedule, and next run in Routines."
            ),
        }],
    }
}

fn persisted_confirmation(
    project: hull_core::ProjectId,
    definition: &RoutineDefinition,
    target_name: &str,
) -> String {
    let schedule = recurrence_label(&definition.recurrence);
    let next_due = definition.next_due.as_ref().filter(|_| definition.enabled);
    let next_run = next_due.map_or_else(
        || "unavailable; do not retry creation, and ask the user to check Routines".to_owned(),
        next_run_label,
    );

    format!(
        "Routine creation succeeded. Saved routine ID: {}. Project: {project}. Persisted target: {target_name} ({}). Persisted schedule: {schedule}. Persisted next run: {next_run}. Only the target seat can list or cancel this routine with project.list_own_routines or project.cancel_own_routine. Use these saved values in the reply. Do not create another routine to complete this confirmation.",
        definition.id, definition.target
    )
}

fn recurrence_label(recurrence: &Recurrence) -> String {
    match recurrence {
        Recurrence::OneOff { at } => format!(
            "one-time at {} UTC (an absolute instant, with no recurring time zone)",
            at.as_utc()
        ),
        Recurrence::Daily { at_local, zone } => {
            format!("daily at {at_local} in {}", zone.name())
        }
        Recurrence::Monthly {
            day_of_month,
            at_local,
            zone,
        } => {
            format!(
                "monthly on day {day_of_month} at {at_local} in {}",
                zone.name()
            )
        }
        Recurrence::Weekly {
            weekdays,
            at_local,
            zone,
        } => {
            let weekdays = weekdays
                .iter()
                .map(|weekday| match (*weekday).to_monday_one_offset() {
                    1 => "Monday",
                    2 => "Tuesday",
                    3 => "Wednesday",
                    4 => "Thursday",
                    5 => "Friday",
                    6 => "Saturday",
                    7 => "Sunday",
                    _ => "unknown weekday",
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("weekly on {weekdays} at {at_local} in {}", zone.name())
        }
    }
}

fn next_run_label(due: &NextDue) -> String {
    let Some(resolved_at) = due.resolved_at else {
        return match &due.nominal {
            NominalScheduledOccurrenceKey::OneOff { at, .. } => {
                format!("unresolved one-time instant {} UTC", at.as_utc())
            }
            NominalScheduledOccurrenceKey::Recurring {
                local, zone_name, ..
            } => format!("unresolved local time {local} in {zone_name}"),
        };
    };
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            format!("{} UTC", resolved_at.as_utc())
        }
        NominalScheduledOccurrenceKey::Recurring {
            local, zone_name, ..
        } => format!("{local} in {zone_name} ({} UTC)", resolved_at.as_utc()),
    }
}

fn recurrence(arguments: &CreateRoutineArguments) -> Option<Recurrence> {
    match arguments.schedule_kind.as_str() {
        "one_off" => {
            let at = arguments.at.as_ref()?;
            let value = serde_json::from_value(serde_json::Value::String(at.clone())).ok()?;
            Some(Recurrence::OneOff { at: value })
        }
        "daily" | "weekly" | "monthly" => {
            let at_local = arguments.time.as_ref()?.parse::<jiff::civil::Time>().ok()?;
            let zone = ValidatedZone::parse(arguments.timezone.as_deref()?).ok()?;
            if arguments.schedule_kind == "daily" {
                Some(Recurrence::Daily { at_local, zone })
            } else if arguments.schedule_kind == "monthly" {
                let day_of_month = arguments
                    .day_of_month
                    .filter(|day| (1..=31).contains(day))?;
                Some(Recurrence::Monthly {
                    day_of_month,
                    at_local,
                    zone,
                })
            } else {
                let requested_days = arguments.weekdays.as_ref()?;
                if requested_days.is_empty()
                    || requested_days
                        .iter()
                        .enumerate()
                        .any(|(index, day)| requested_days[..index].contains(day))
                {
                    return None;
                }
                let weekdays = requested_days
                    .iter()
                    .map(|day| jiff::civil::Weekday::from_monday_one_offset(*day).ok())
                    .collect::<Option<Vec<_>>>()?;
                Some(Recurrence::Weekly {
                    weekdays,
                    at_local,
                    zone,
                })
            }
        }
        _ => None,
    }
}

fn invalid_arguments() -> ToolOutcome {
    ToolOutcome::Error {
        code: "invalid_routine".into(),
        message: "routine needs a title, instruction, project seat, and valid schedule".into(),
    }
}

#[cfg(test)]
mod tests;
