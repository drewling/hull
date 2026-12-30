//! User-directed changes from project-free Hull chat. No title-based mutation.
use super::*;
use crate::tools::{invalid_tool_arguments, schema};
use hull_core::{EditRoutineInput, IntervalLimit, ProjectId, ToolCall, ToolSchema};
use serde_json::{Value, json};

pub(crate) fn list_schema() -> ToolSchema {
    schema(
        "list_routines",
        json!({"type":"object","description":"List saved routines across active projects, with seat, schedule, progress, ID and revision. Follow next_offset before deciding a name is unique.","properties":{"offset":{"type":"integer"}},"additionalProperties":false}),
    )
}

pub(crate) fn change_schema() -> ToolSchema {
    let mut schedule = crate::tools::project::project_create_routine_schema().schema;
    if let Some(fields) = schedule
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        for key in [
            "title",
            "target",
            "instruction",
            "report_requested",
            "runs",
            "until",
        ] {
            fields.remove(key);
        }
    }
    let fields = &mut schedule["properties"];
    for (field, description) in [
        (
            "schedule_kind",
            "For intervals set minutes or hours. For calendar schedules use local time and timezone.",
        ),
        ("every", "Number of days, weeks or months between repeats."),
        ("time", "Local HH:MM."),
        ("timezone", "IANA name, e.g. Europe/London."),
        ("weekdays", "Weekly days: Monday=1 through Sunday=7."),
        (
            "day_of_month",
            "Day 1–31. Months without this day are skipped.",
        ),
        ("hours", "Elapsed hours between runs."),
        ("minutes", "Elapsed minutes between runs."),
        (
            "at",
            "RFC 3339 first instant or calendar start date with offset.",
        ),
    ] {
        fields[field]["description"] = json!(description);
    }
    schedule["required"] = json!(["schedule_kind"]);
    schedule["description"] = json!(
        "Choose schedule_kind and only the changed fields. Omitted time, zone, period, weekdays and start are retained for the same frequency. Specify ends separately."
    );
    schema(
        "change_routine",
        json!({"type":"object","description":"Only on the user's request: edit in place or delete future runs. Find the exact target via list_routines in code_mode; ask if ambiguous. Never infer an ID from a title. Omit unchanged fields. Runs is a total, not remaining. Confirm the returned state.","properties":{
        "routine_id":{"type":"string"},"revision":{"type":"integer"},"action":{"type":"string","enum":["edit","delete"]},
        "title":{"type":"string"},"instruction":{"type":"string"},"report_requested":{"type":"boolean"},"schedule":schedule,
        "runs":{"type":"integer"},"until":{"type":"string","description":"Inclusive RFC 3339 timestamp with offset."},"never":{"type":"boolean","description":"True removes an end condition."}
    },"required":["routine_id","revision","action"],"additionalProperties":false}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    routine_id: RoutineId,
    revision: RoutineRevision,
    action: String,
    title: Option<String>,
    instruction: Option<String>,
    report_requested: Option<bool>,
    schedule: Option<Schedule>,
    runs: Option<u32>,
    until: Option<Timestamp>,
    never: Option<bool>,
}

fn summary(d: &RoutineDefinition) -> Value {
    json!({"routine_id":d.id,"revision":d.revision,"project_id":d.scope.project(),"seat_id":d.target,"title":d.work.outcome,
        "schedule":recurrence_label(&d.recurrence),"runs_started":d.runs_started,"report_requested":d.report_requested,
        "state":if d.enabled && d.next_due.is_some(){"active"}else if d.paused_ranges.last().is_some_and(|r|r.resumed_at.is_none()){"paused"}else{"finished"},
        "next_run":d.next_due.as_ref().filter(|_| d.enabled).map(next_run_label)})
}

// Editing only the weekday or time must not reset an off-week or the first elapsed slot.
fn change_cadence(old: &Recurrence, mut patch: Schedule) -> Option<Recurrence> {
    if let Recurrence::Interval { minutes, first, .. } = old
        && patch.schedule_kind == "interval"
    {
        if patch.minutes.is_none() && patch.hours.is_none() {
            patch.minutes = Some(*minutes);
        }
        if patch.delay_seconds.is_none() {
            patch.at.get_or_insert(*first);
        }
    }
    let mut anchor = None;
    if matches!(patch.schedule_kind.as_str(), "daily" | "weekly" | "monthly") {
        match old {
            Recurrence::Daily {
                at_local,
                zone,
                repeat,
            }
            | Recurrence::Weekly {
                at_local,
                zone,
                repeat,
                ..
            }
            | Recurrence::Monthly {
                at_local,
                zone,
                repeat,
                ..
            } => {
                patch.time.get_or_insert_with(|| at_local.to_string());
                patch.timezone.get_or_insert_with(|| zone.name().to_owned());
                if patch.at.is_none() {
                    anchor = Some(repeat.anchor);
                }
                if matches!(
                    (old, patch.schedule_kind.as_str()),
                    (Recurrence::Daily { .. }, "daily")
                        | (Recurrence::Weekly { .. }, "weekly")
                        | (Recurrence::Monthly { .. }, "monthly")
                ) {
                    patch.every.get_or_insert(repeat.every);
                }
            }
            _ => (),
        }
        if let Recurrence::Weekly { weekdays, .. } = old
            && patch.schedule_kind == "weekly"
        {
            patch.weekdays.get_or_insert_with(|| {
                weekdays
                    .iter()
                    .map(|day| day.to_monday_one_offset())
                    .collect()
            });
        }
        if let Recurrence::Monthly { day_of_month, .. } = old
            && patch.schedule_kind == "monthly"
        {
            patch.day_of_month.get_or_insert(*day_of_month);
        }
    }
    let mut updated = recurrence(&patch)?;
    if let Some(anchor) = anchor
        && let Recurrence::Daily { repeat, .. }
        | Recurrence::Weekly { repeat, .. }
        | Recurrence::Monthly { repeat, .. } = &mut updated
    {
        repeat.anchor = anchor;
    }
    updated.has_matching_date().then_some(updated)
}

fn edited(mut d: RoutineDefinition, change: Change) -> Option<EditRoutineInput> {
    let now = Timestamp::now();
    if let Some(title) = change.title {
        d.work.outcome = title;
    }
    if let Some(instruction) = change.instruction {
        d.work.instruction = instruction;
    }
    if let Some(report) = change.report_requested {
        d.report_requested = report;
    }
    let previous = d.recurrence.limit();
    if let Some(schedule) = change.schedule {
        d.recurrence = change_cadence(&d.recurrence, schedule)?;
        if d.recurrence.repeats() {
            d.recurrence.set_limit(previous);
        }
    }
    let end = match (change.runs, change.until, change.never) {
        (Some(n), None, None) if n > 0 && n >= d.runs_started => Some(IntervalLimit::Runs(n)),
        (None, Some(at), None) => Some(IntervalLimit::Until(at)),
        (None, None, Some(true)) => Some(IntervalLimit::Never),
        (None, None, None) => None,
        _ => return None,
    };
    if let Some(limit) = end {
        if !d.recurrence.repeats() {
            return None;
        }
        d.recurrence.set_limit(limit);
    }
    let expected_due = d.next_due.take();
    d.revision = d.revision.next()?;
    d.next_due = crate::routine_scheduler::next_due(&d, now);
    Some(EditRoutineInput {
        routine: d.id,
        expected_revision: change.revision,
        expected_due,
        scheduled_at: now,
        definition: d,
    })
}

pub(crate) async fn execute(
    runtime: &Runtime,
    context: &ToolExecutionContext,
    call: &ToolCall,
    cancellation: &CancellationToken,
) -> ToolOutcome {
    let caller = (context.run.run, context.attempt, context.run.owner);
    if context.run.project().is_some() || caller.2 != runtime.hull_seat_id() {
        return tool_error(
            "not_authorized",
            "Only Hull chat can manage the user's routines.",
        );
    }
    if call.name() == "list_routines" {
        let offset = match call.arguments().get("offset") {
            Some(n) => match serde_json::from_value::<u32>(n.clone()) {
                Ok(n) => n,
                Err(_) => return invalid_tool_arguments(),
            },
            None => 0,
        };
        return match runtime
            .store_call(move |s| s.chat_routines(caller, offset))
            .await
        {
            Ok(rows) => {
                let next = (rows.len() > 25).then(|| offset.saturating_add(25));
                let items = rows
                    .into_iter()
                    .take(25)
                    .map(|(project, seat, d)| {
                        let mut item = summary(&d);
                        item["project"] = json!(project);
                        item["seat"] = json!(seat);
                        item
                    })
                    .collect::<Vec<_>>();
                tool_success(json!({"routines":items,"next_offset":next}).to_string())
            }
            Err(error) => tool_error("routine_read_failed", error.to_string()),
        };
    }
    let Ok(change) = serde_json::from_value::<Change>(call.arguments().clone()) else {
        return invalid_tool_arguments();
    };
    let id = change.routine_id;
    let Ok(Some((project, item))) = runtime
        .store_call(move |s| s.routine_with_project(id))
        .await
    else {
        return own_routine_not_found();
    };
    if item.deleted_at.is_some() || item.definition.revision != change.revision {
        return changed();
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Cancelled;
    }
    let delete = change.action == "delete";
    let result = if delete
        && call
            .arguments()
            .as_object()
            .is_some_and(|fields| fields.len() == 3)
    {
        runtime
            .store_change(Some(project), None, move |store| {
                store.delete_routine_from_chat(&item.definition, caller)
            })
            .await
    } else if change.action == "edit"
        && call
            .arguments()
            .as_object()
            .is_some_and(|fields| fields.len() > 3)
    {
        let Some(input) = edited(item.definition, change) else {
            return invalid_tool_arguments();
        };
        runtime
            .store_change(Some(project), None, move |store| {
                store.edit_routine_from_chat(input, caller)
            })
            .await
    } else {
        return invalid_tool_arguments();
    };
    if let Err(e) = result {
        return tool_error(
            "routine_change_failed",
            format!("{e}. List routines again; do not overwrite a concurrent edit."),
        );
    }
    read_back(runtime, project, id, delete).await
}
fn changed() -> ToolOutcome {
    tool_error(
        "routine_changed",
        "The routine changed or was deleted. List again before making a change.",
    )
}
async fn read_back(
    runtime: &Runtime,
    project: ProjectId,
    id: RoutineId,
    delete: bool,
) -> ToolOutcome {
    match read_routine(runtime, project, id).await {
        Ok(Some(item)) if delete && item.deleted_at.is_some() => cancelled_routine(id, false),
        Ok(Some(item)) if !delete && item.deleted_at.is_none() => {
            tool_success(summary(&item.definition).to_string())
        }
        _ => tool_error(
            "routine_read_failed",
            "Could not confirm the new state. List routines before trying again.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weekday_only_edit_keeps_the_phase_and_progress_of_a_partly_completed_series() {
        use jiff::civil::{Weekday, date, time};
        let repeat = hull_core::CalendarRepeat {
            every: 2,
            anchor: date(2026, 1, 5),
            limit: IntervalLimit::Runs(6),
        };
        let old = Recurrence::Weekly {
            at_local: time(9, 0, 0, 0),
            zone: ValidatedZone::parse("America/New_York").unwrap(),
            weekdays: vec![Weekday::Monday],
            repeat,
        };
        let mut d = super::super::tests::routine_definition(ProjectId::new(), SeatId::new());
        d.recurrence = old;
        d.runs_started = 3;
        let change=serde_json::from_value(json!({"action":"edit","routine_id":d.id,"revision":1,"schedule":{"schedule_kind":"weekly","weekdays":[5]}})).unwrap();
        let updated = edited(d, change).unwrap().definition;
        assert_eq!(updated.runs_started, 3);
        assert_eq!(updated.recurrence.calendar(), Some(repeat));
        let off_week = Timestamp::from_utc("2026-01-12T00:00:00Z".parse().unwrap()).unwrap();
        let next = crate::routine_preview(&updated.recurrence, 3, off_week, None).unwrap();
        assert_eq!(
            next.as_utc(),
            "2026-01-23T14:00:00Z".parse::<jiff::Timestamp>().unwrap()
        );
    }
}
