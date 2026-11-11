use crate::{
    AuthoredRoutineInput, CommandId, ContentBlock, CreateRoutineInput, RoutineLastRunState,
    RoutineListItem, RoutineListPage, Runtime, RuntimeError, ToolExecutionContext, ToolOutcome,
};
use hull_core::{
    MessageId, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey, PausedRange,
    PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId,
    Timestamp, ValidatedZone,
};
use serde::Deserialize;
use std::future::Future;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRoutineArguments {
    title: String,
    instruction: String,
    target: SeatId,
    schedule_kind: String,
    at: Option<String>,
    time: Option<String>,
    timezone: Option<String>,
    weekdays: Option<Vec<i8>>,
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

pub(crate) async fn list_own_routines(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine listing was admitted but did not start".into(),
        };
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
    let page = runtime
        .list_routines(
            project,
            arguments.offset.unwrap_or(0),
            ROUTINE_LIST_PAGE_SIZE,
        )
        .await;
    match page {
        Ok(page) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: format_own_routines(page, context.run.owner),
            }],
        },
        Err(_) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "could not confirm the saved routines for this seat; do not assume the list is empty".into(),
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
    let title = bounded_title(&definition.work.outcome, 160);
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
            format!("{state} at {} UTC", last_run.at.as_utc().to_rfc3339())
        },
    );
    format!(
        "- {title} (ID: {}) | {state} | {} | next run: {next_run} | last run: {last_run}",
        definition.id,
        recurrence_label(&definition.recurrence)
    )
}

fn bounded_title(title: &str, max_chars: usize) -> String {
    let mut chars = title.chars();
    let bounded = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{bounded}…")
    } else {
        bounded
    }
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine cancellation was admitted but did not start".into(),
        };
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
    let item = match runtime.routine(project, arguments.routine_id).await {
        Ok(Some(item)) if item.definition.target == seat => item,
        Ok(_) => return own_routine_not_found(),
        Err(_) => {
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                    message: "routine ownership could not be verified; no cancellation was applied; list your routines before retrying".into(),
            };
        }
    };
    if item.deleted_at.is_some() {
        return cancelled_routine(arguments.routine_id, true);
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine cancellation did not start; no change was applied".into(),
        };
    }
    let input = hull_store::DeleteOwnRoutineInput {
        command_id: CommandId::from_uuid(call.id().as_uuid()),
        project,
        seat,
        run: context.run.run,
        routine: arguments.routine_id,
        expected_revision: item.definition.revision,
    };
    match runtime.delete_own_routine(input).await {
        Ok(()) => cancelled_routine(arguments.routine_id, false),
        Err(crate::RuntimeError::Store(hull_store::StoreError::RoutineNotFound)) => {
            own_routine_not_found()
        }
        Err(crate::RuntimeError::Store(hull_store::StoreError::RevisionConflict)) => {
            ToolOutcome::Error {
                code: "routine_changed".into(),
                message: "routine changed before cancellation; no change was applied; list your routines and retry".into(),
            }
        }
        Err(_) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "routine cancellation was not confirmed; check your routine list before retrying".into(),
        },
    }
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
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine creation was admitted but did not start".into(),
        };
    }
    let Ok(arguments) = serde_json::from_value::<CreateRoutineArguments>(call.arguments().clone())
    else {
        return invalid_arguments();
    };
    if arguments.title.trim().is_empty() || arguments.instruction.trim().is_empty() {
        return invalid_arguments();
    }
    let Some(recurrence) = recurrence(&arguments) else {
        return invalid_arguments();
    };
    let Some(project) = context.run.project() else {
        return super::no_project();
    };
    let Ok(scope) = Scope::new(project, None, None) else {
        return invalid_arguments();
    };
    let call_uuid = call.id().as_uuid();
    let routine = RoutineId::from_uuid(call_uuid);
    let message_id = MessageId::from_uuid(call_uuid);
    let Ok(authored) = runtime
        .author_routine_input_for_tool(project, arguments.instruction.clone(), message_id)
        .await
    else {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine input could not be pinned; check project routines before retrying"
                .into(),
        };
    };
    let definition = RoutineDefinition {
        id: routine,
        revision: RoutineRevision::FIRST,
        scope,
        target: arguments.target,
        work: PinnedRoutineWork {
            outcome: arguments.title,
            done_condition: "The routine's requested work is complete and verified.".into(),
            payload: authored.payload,
            source_revision: authored.source_revision,
        },
        recurrence,
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::<PausedRange>::new(),
        next_due: None,
    };
    let input = CreateRoutineInput {
        command_id: CommandId::from_uuid(call_uuid),
        scheduled_at: Timestamp::now(),
        definition,
    };
    match runtime
        .create_routine_for_lead(input, context.run.run, context.run.owner)
        .await
    {
        Ok(()) => {
            let item = runtime.routine(project, routine).await;
            let Ok(Some(item)) = item else {
                return created_without_readback(routine, project);
            };
            if item.deleted_at.is_some()
                || item.definition.id != routine
                || item.definition.scope.project() != project
            {
                return created_without_readback(routine, project);
            }
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: persisted_confirmation(project, &item.definition),
                }],
            }
        }
        Err(_) => ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine creation was not confirmed; read project routines before retrying"
                .into(),
        },
    }
}

pub(crate) async fn create_own_routine(
    runtime: &Runtime,
    context: ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine creation was admitted but did not start".into(),
        };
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
    let call_uuid = call.id().as_uuid();
    let routine = RoutineId::from_uuid(call_uuid);
    let message_id = MessageId::from_uuid(call_uuid);
    let pin = runtime.author_routine_input_for_tool(project, arguments.instruction, message_id);
    let submit_cancellation = cancellation.clone();
    pin_then_submit_own_routine(&cancellation, pin, |authored| async move {
        let definition = RoutineDefinition {
            id: routine,
            revision: RoutineRevision::FIRST,
            scope,
            target: seat,
            work: PinnedRoutineWork {
                outcome: arguments.title,
                done_condition: "The routine's requested work is complete and verified.".into(),
                payload: authored.payload,
                source_revision: authored.source_revision,
            },
            recurrence: Recurrence::OneOff { at },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::<PausedRange>::new(),
            next_due: None,
        };
        let input = CreateRoutineInput {
            command_id: CommandId::from_uuid(call_uuid),
            scheduled_at: Timestamp::now(),
            definition,
        };
        if submit_cancellation.is_cancelled() {
            return ToolOutcome::Error {
                code: "outcome_unknown".into(),
                    message: "routine creation stopped after input pinning and before this submission; check your routine list before retrying".into(),
            };
        }
        match runtime
            .create_routine_for_seat(
                input,
                context.run.run,
                context.run.owner,
                &submit_cancellation,
            )
            .await
        {
            Ok(Some(())) => {
                let Ok(Some(item)) = runtime.routine(project, routine).await else {
                    return created_without_readback(routine, project);
                };
                if item.deleted_at.is_some()
                    || item.definition.id != routine
                    || item.definition.scope.project() != project
                    || item.definition.target != seat
                {
                    return created_without_readback(routine, project);
                }
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: persisted_confirmation(project, &item.definition),
                    }],
                }
            }
            Ok(None) => ToolOutcome::Error {
                code: "outcome_unknown".into(),
                    message: "routine creation stopped during payload verification, before Store submission; check your routine list before retrying".into(),
            },
            Err(_) => ToolOutcome::Error {
                code: "outcome_unknown".into(),
                    message: "routine creation was not confirmed; list your routines before retrying".into(),
            },
        }
    })
    .await
}

async fn pin_then_submit_own_routine<F, Fut>(
    cancellation: &CancellationToken,
    pin: impl Future<Output = Result<AuthoredRoutineInput, RuntimeError>>,
    submit: F,
) -> ToolOutcome
where
    F: FnOnce(AuthoredRoutineInput) -> Fut,
    Fut: Future<Output = ToolOutcome>,
{
    let Ok(authored) = pin.await else {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
            message: "routine input could not be pinned; check your routine list before retrying"
                .into(),
        };
    };
    if cancellation.is_cancelled() {
        return ToolOutcome::Error {
            code: "outcome_unknown".into(),
                message: "routine creation stopped after input pinning and before this submission; check your routine list before retrying".into(),
        };
    }
    submit(authored).await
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

fn persisted_confirmation(project: hull_core::ProjectId, definition: &RoutineDefinition) -> String {
    let schedule = recurrence_label(&definition.recurrence);
    let next_due = definition.next_due.as_ref().filter(|_| definition.enabled);
    let next_run = next_due.map_or_else(
        || "unavailable; do not retry creation, and ask the user to check Routines".to_owned(),
        next_run_label,
    );

    format!(
        "Routine creation succeeded. Saved routine ID: {}. Project: {project}. Persisted target seat ID: {}. Persisted schedule: {schedule}. Persisted next run: {next_run}. Use these saved values in the reply. Do not create another routine to complete this confirmation.",
        definition.id, definition.target
    )
}

fn recurrence_label(recurrence: &Recurrence) -> String {
    match recurrence {
        Recurrence::OneOff { at } => format!(
            "one-time at {} UTC (an absolute instant, with no recurring time zone)",
            at.as_utc().to_rfc3339()
        ),
        Recurrence::Daily { at_local, zone } => {
            format!("daily at {at_local} in {}", zone.name())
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
                format!(
                    "unresolved one-time instant {} UTC",
                    at.as_utc().to_rfc3339()
                )
            }
            NominalScheduledOccurrenceKey::Recurring {
                local, zone_name, ..
            } => format!("unresolved local time {local} in {zone_name}"),
        };
    };
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            format!("{} UTC", resolved_at.as_utc().to_rfc3339())
        }
        NominalScheduledOccurrenceKey::Recurring {
            local, zone_name, ..
        } => format!(
            "{local} in {zone_name} ({} UTC)",
            resolved_at.as_utc().to_rfc3339()
        ),
    }
}

fn recurrence(arguments: &CreateRoutineArguments) -> Option<Recurrence> {
    match arguments.schedule_kind.as_str() {
        "one_off" => {
            let at = arguments.at.as_ref()?;
            let value = serde_json::from_value(serde_json::Value::String(at.clone())).ok()?;
            Some(Recurrence::OneOff { at: value })
        }
        "daily" | "weekly" => {
            let at_local = arguments.time.as_ref()?.parse::<jiff::civil::Time>().ok()?;
            let zone = ValidatedZone::parse(arguments.timezone.as_deref()?).ok()?;
            if arguments.schedule_kind == "daily" {
                Some(Recurrence::Daily { at_local, zone })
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
mod tests {
    use super::{
        CreateRoutineArguments, created_without_readback, format_own_routines,
        persisted_confirmation, pin_then_submit_own_routine, recurrence,
    };
    use crate::{
        AuthoredRoutineInput, ContentBlock, RoutineListItem, RoutineListPage, ToolOutcome,
    };
    use hull_core::{
        ArtifactRef, ContentHash, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
        PinnedRoutineWork, ProjectId, ProjectRelativePath, Recurrence, RoutineDefinition,
        RoutineId, RoutineRevision, Scope, SeatId, SourceRevision, Timestamp, ValidatedZone,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::oneshot;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn stop_during_own_routine_input_pinning_prevents_submission() {
        let authored = AuthoredRoutineInput {
            payload: ArtifactRef {
                path: ProjectRelativePath::new(".hull/work-inputs/pinned.json").unwrap(),
                content_hash: ContentHash::sha256(b"pinned instruction"),
                media_type: Some("application/json".into()),
            },
            source_revision: SourceRevision::new(
                ProjectRelativePath::new(".hull/work-inputs/pinned.json").unwrap(),
                ContentHash::sha256(b"pinned instruction"),
            ),
        };
        let cancellation = CancellationToken::new();
        let (pin_started_tx, pin_started_rx) = oneshot::channel();
        let (resume_pin_tx, resume_pin_rx) = oneshot::channel();
        let pin = async move {
            let _test_result = pin_started_tx.send(());
            resume_pin_rx.await.unwrap();
            Ok(authored)
        };
        let submissions = Arc::new(AtomicUsize::new(0));
        let submit_count = Arc::clone(&submissions);
        let submit = move |_| {
            submit_count.fetch_add(1, Ordering::SeqCst);
            std::future::ready(ToolOutcome::Error {
                code: "outcome_unknown".into(),
                message: "submission reached".into(),
            })
        };
        let mut outcome = Box::pin(pin_then_submit_own_routine(&cancellation, pin, submit));

        tokio::select! {
            started = pin_started_rx => assert!(started.is_ok()),
            _ = &mut outcome => panic!("routine submission should remain behind input pinning"),
        }
        cancellation.cancel();
        resume_pin_tx.send(()).unwrap();

        let outcome = outcome.await;
        assert!(matches!(
            outcome,
            ToolOutcome::Error { message, .. }
                if message.contains("stopped after input pinning")
        ));
        assert_eq!(submissions.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn weekly_recurrence_requires_distinct_weekdays() {
        let mut arguments = CreateRoutineArguments {
            title: "Review reports".into(),
            instruction: "Review the latest reports".into(),
            target: hull_core::SeatId::new(),
            schedule_kind: "weekly".into(),
            at: None,
            time: Some("09:30".into()),
            timezone: Some("America/Chicago".into()),
            weekdays: Some(Vec::new()),
        };
        assert!(recurrence(&arguments).is_none());

        arguments.weekdays = Some(vec![1, 1]);
        assert!(recurrence(&arguments).is_none());

        arguments.weekdays = Some(vec![1, 5]);
        assert!(recurrence(&arguments).is_some());
    }

    #[test]
    fn own_routine_listing_excludes_other_seats_and_deleted_records() {
        let project = ProjectId::new();
        let seat = SeatId::new();
        let other_seat = SeatId::new();
        let mut own = routine_definition(project, seat);
        own.work.outcome = "My daily review".into();
        let mut other = routine_definition(project, other_seat);
        other.work.outcome = "Another seat's routine".into();
        let mut deleted = routine_definition(project, seat);
        deleted.work.outcome = "Deleted routine".into();
        let page = RoutineListPage {
            routines: vec![
                RoutineListItem {
                    definition: own,
                    deleted_at: None,
                    last_run: None,
                },
                RoutineListItem {
                    definition: other,
                    deleted_at: None,
                    last_run: None,
                },
                RoutineListItem {
                    definition: deleted,
                    deleted_at: Some(Timestamp::now()),
                    last_run: None,
                },
            ],
            next_offset: Some(25),
        };

        let listing = format_own_routines(page, seat);

        assert!(listing.contains("My daily review"));
        assert!(!listing.contains("Another seat's routine"));
        assert!(!listing.contains("Deleted routine"));
        assert!(listing.contains("Continue with offset 25"));
    }

    #[test]
    fn persisted_confirmation_reports_saved_schedule_and_next_run() {
        let project = ProjectId::new();
        let target = SeatId::new();
        let mut definition = routine_definition(project, target);
        let zone = ValidatedZone::parse("America/Chicago").unwrap();
        let local: jiff::civil::DateTime = "2026-11-06T09:30:00".parse().unwrap();
        let resolved_at = Timestamp::from_utc("2026-11-06T15:30:00Z".parse().unwrap());
        let due = hull_core::NextDue {
            nominal: NominalScheduledOccurrenceKey::Recurring {
                routine: definition.id,
                revision: definition.revision,
                local,
                zone_name: zone.name().to_owned(),
            },
            resolved_at: Some(resolved_at),
        };
        definition.recurrence = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Monday, jiff::civil::Weekday::Friday],
            at_local: "09:30".parse().unwrap(),
            zone,
        };
        definition.next_due = Some(due.clone());
        let confirmation = persisted_confirmation(project, &definition);

        assert!(confirmation.contains(&format!("Persisted target seat ID: {target}.")));
        assert!(confirmation.contains("weekly on Monday, Friday at 09:30:00 in America/Chicago"));
        assert!(confirmation.contains("2026-11-06T09:30:00 in America/Chicago"));
        assert!(confirmation.contains(&format!("{} UTC)", resolved_at.as_utc().to_rfc3339())));

        let mut unresolved_definition = definition.clone();
        let unresolved_due = NextDue {
            nominal: definition.next_due.as_ref().unwrap().nominal.clone(),
            resolved_at: None,
        };
        unresolved_definition.next_due = Some(unresolved_due.clone());
        let unresolved = persisted_confirmation(project, &unresolved_definition);
        assert!(
            unresolved.contains("unresolved local time 2026-11-06T09:30:00 in America/Chicago")
        );
        assert!(!unresolved.contains(" UTC)"));

        let mut missing_due_definition = definition.clone();
        missing_due_definition.next_due = None;
        let unavailable = persisted_confirmation(project, &missing_due_definition);
        assert!(unavailable.contains("Persisted next run: unavailable"));
        assert!(unavailable.contains("Do not create another routine"));

        let mut disabled_definition = definition.clone();
        disabled_definition.enabled = false;
        assert!(
            persisted_confirmation(project, &disabled_definition)
                .contains("Persisted next run: unavailable")
        );

        let ToolOutcome::Success { content } = created_without_readback(definition.id, project)
        else {
            panic!("a confirmed create must remain a success when readback fails");
        };
        assert!(matches!(
            content.as_slice(),
            [ContentBlock::Text { text }] if text.contains("Do not create another routine")
        ));
    }

    fn routine_definition(project: ProjectId, target: SeatId) -> RoutineDefinition {
        let path = ProjectRelativePath::new("project/routine.json").unwrap();
        RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: Scope::new(project, None, None).unwrap(),
            target,
            work: PinnedRoutineWork {
                outcome: "Review support tickets".into(),
                done_condition: "The requested review is complete".into(),
                payload: ArtifactRef {
                    path: path.clone(),
                    content_hash: ContentHash::sha256(b"routine payload"),
                    media_type: Some("application/json".into()),
                },
                source_revision: SourceRevision::new(path, ContentHash::sha256(b"source")),
            },
            recurrence: Recurrence::Daily {
                at_local: "09:30".parse().unwrap(),
                zone: ValidatedZone::parse("America/Chicago").unwrap(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        }
    }
}
