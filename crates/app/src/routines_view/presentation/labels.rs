//! Routine labels: recurrence, time zone, next run and last run text.
use super::editor::weekly_pattern_label;
use super::*;
use jiff::tz::TimeZone;

pub(in crate::routines_view) fn recurrence_label(recurrence: &hull_core::Recurrence) -> String {
    let every = |n: u64, unit: Unit| {
        if n == 1 {
            format!("Every {}", unit.label(true))
        } else {
            format!("Every {n} {}", unit.label(false))
        }
    };
    let clock = |time: &jiff::civil::Time| clock_label(time.hour(), time.minute());
    match recurrence {
        Recurrence::Interval { minutes, .. } => {
            let (unit, n) = Unit::elapsed(*minutes);
            every(n, unit)
        }
        Recurrence::OneOff { at } => format!(
            "Once · {}",
            at.as_utc()
                .to_zoned_datetime(TimeZone::system())
                .strftime("%a, %b %-d %-I:%M %p")
        ),
        Recurrence::Daily {
            repeat, at_local, ..
        } => format!(
            "{} {}",
            every(repeat.every.into(), Unit::Days),
            clock(at_local)
        ),
        Recurrence::Weekly {
            weekdays,
            repeat,
            at_local,
            ..
        } => {
            let days = weekly_pattern_label(weekdays);
            if repeat.every == 1 && days == "Weekdays" {
                format!("Weekdays {}", clock(at_local))
            } else {
                format!(
                    "{} · {days} {}",
                    every(repeat.every.into(), Unit::Weeks),
                    clock(at_local)
                )
            }
        }
        Recurrence::Monthly {
            day_of_month,
            repeat,
            ..
        } => format!(
            "{} · day {day_of_month}",
            every(repeat.every.into(), Unit::Months)
        ),
    }
}

pub(in crate::routines_view) fn schedule_summary(
    schedule: &Recurrence,
    editing: Option<&RoutineDefinition>,
    now: Timestamp,
) -> String {
    let started = editing.map_or(0, |r| r.runs_started);
    let Some(next) = hull_runtime::routine_preview(schedule, started, now, editing) else {
        return "No runs left. It will be saved as Finished.".into();
    };
    let zone = interval::schedule_zone(Some(schedule));
    let mut summary = recurrence_label(schedule).replace(" · ", " on ");
    if let Recurrence::Monthly { at_local, .. } = schedule {
        summary.push_str(&format!(
            " at {}",
            clock_label(at_local.hour(), at_local.minute())
        ));
    }
    let end = match schedule.limit() {
        IntervalLimit::Never => String::new(),
        IntervalLimit::Runs(1) => ", 1 run".to_owned(),
        IntervalLimit::Runs(n) => format!(", {n} runs"),
        IntervalLimit::Until(at) => format!(
            " until {}",
            at.as_utc()
                .to_zoned_datetime(zone.clone())
                .strftime("%a, %b %-d at %-I:%M %p")
        ),
    };
    let next = next.as_utc().to_zoned_datetime(zone.clone());
    let date = if next.date() == now.as_utc().to_zoned_datetime(zone).date() {
        "today at %-I:%M %p"
    } else {
        "%a, %b %-d at %-I:%M %p"
    };
    format!("{summary}{end}. Next run {}.", next.strftime(date))
}

pub(in crate::routines_view) fn local_zone_label_at(at_utc: jiff::Timestamp) -> String {
    let system_zone = TimeZone::system();
    let offset_seconds = at_utc
        .to_zoned_datetime(system_zone.clone())
        .offset()
        .seconds();
    local_zone_label(system_zone.iana_name(), offset_seconds)
}

pub(in crate::routines_view) fn local_zone_label(
    zone_name: Option<&str>,
    offset_seconds: i32,
) -> String {
    zone_name
        .and_then(recognized_short_zone_label)
        .map_or_else(|| utc_offset_label(offset_seconds), str::to_owned)
}

pub(in crate::routines_view) fn utc_offset_label(offset_seconds: i32) -> String {
    if offset_seconds == 0 {
        return "UTC".to_owned();
    }

    let sign = if offset_seconds < 0 { "-" } else { "+" };
    let magnitude = offset_seconds.unsigned_abs();
    let hours = magnitude / 3_600;
    let minutes = (magnitude % 3_600) / 60;
    let seconds = magnitude % 60;

    match (minutes, seconds) {
        (0, 0) => format!("UTC{sign}{hours}"),
        (_, 0) => format!("UTC{sign}{hours}:{minutes:02}"),
        _ => format!("UTC{sign}{hours}:{minutes:02}:{seconds:02}"),
    }
}

pub(in crate::routines_view) fn short_zone_label(zone: &str) -> String {
    recognized_short_zone_label(zone).map_or_else(
        || zone.rsplit('/').next().unwrap_or(zone).replace('_', " "),
        str::to_owned,
    )
}

pub(in crate::routines_view) fn recognized_short_zone_label(zone: &str) -> Option<&'static str> {
    Some(match zone {
        "America/Los_Angeles" | "America/Vancouver" | "America/Tijuana" => "PT",
        "America/Denver" | "America/Edmonton" | "America/Boise" => "MT",
        "America/Chicago" | "America/Winnipeg" | "America/Mexico_City" => "CT",
        "America/New_York" | "America/Toronto" | "America/Detroit" => "ET",
        "America/Phoenix" => "MST",
        "Etc/UTC" | "UTC" => "UTC",
        _ => return None,
    })
}

pub(in crate::routines_view) fn weekday_label(monday_one_offset: i8) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .get(usize::try_from(monday_one_offset - 1).unwrap_or_default())
        .copied()
        .unwrap_or("Day")
}

pub(in crate::routines_view) fn next_run_label(
    routine: &RoutineDefinition,
    has_scheduled_occurrence: bool,
) -> String {
    if let hull_core::Recurrence::OneOff { at } = routine.recurrence
        && at > Timestamp::now()
    {
        return format!("Next: {}", one_off_date_label(at));
    }
    let Some(due) = routine.next_due.as_ref() else {
        return if matches!(routine.recurrence, hull_core::Recurrence::OneOff { .. }) {
            if has_scheduled_occurrence {
                "—".to_owned()
            } else {
                "Expired".to_owned()
            }
        } else {
            "Next run pending".to_owned()
        };
    };
    let identity = match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff {
            routine: due_routine,
            revision,
            ..
        }
        | NominalScheduledOccurrenceKey::Recurring {
            routine: due_routine,
            revision,
            ..
        } => (*due_routine, *revision),
    };
    if identity != (routine.id, routine.revision) {
        return "Next run pending".to_owned();
    }
    let Some(resolved_at) = due.resolved_at else {
        return "Time unresolved".to_owned();
    };
    if matches!(routine.recurrence, Recurrence::Interval { .. }) {
        return local_run_time(resolved_at);
    }
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            format!("Next: {}", one_off_date_label(resolved_at))
        }
        NominalScheduledOccurrenceKey::Recurring {
            local, zone_name, ..
        } => {
            if routine.recurrence.calendar().is_some_and(|r| r.every > 1) {
                return format!(
                    "Next: {} {}",
                    local.strftime("%a, %b %-d at %-I:%M %p"),
                    short_zone_label(zone_name)
                );
            }
            let weekday = weekday_label(local.date().weekday().to_monday_one_offset());
            let time = local.time();
            format!(
                "Next: {} {} {}",
                weekday,
                clock_label(time.hour(), time.minute()),
                short_zone_label(zone_name),
            )
        }
    }
}

fn one_off_date_label(at: Timestamp) -> String {
    let at_utc = at.as_utc();
    format!(
        "{} {}",
        at_utc
            .to_zoned_datetime(TimeZone::system())
            .strftime("%a, %b %-d at %-I:%M %p"),
        local_zone_label_at(at_utc)
    )
}

pub(in crate::routines_view) fn next_run_tooltip(routine: &RoutineDefinition) -> Option<String> {
    routine
        .next_due
        .as_ref()
        .is_some_and(|due| due.resolved_at.is_none())
        .then(|| "The scheduled local time does not resolve in its time zone.".to_owned())
}

pub(in crate::routines_view) fn last_run_display(
    last_run: Option<hull_core::RoutineLastRun>,
    now: Timestamp,
    timezone: &TimeZone,
    one_off: bool,
) -> (String, Option<String>) {
    let Some(last_run) = last_run else {
        return ("Not run yet".to_owned(), None);
    };
    let state = run_state(last_run.state);
    let (compact, full) = crate::format::format_local_timestamp(last_run.at, now, timezone);
    let label = if one_off && last_run.state == hull_core::RoutineLastRunState::Ok {
        format!("Ran {compact}")
    } else {
        format!("{state} · {compact}")
    };
    (label, Some(format!("{state} · {full}")))
}

/// Whether the routine's last run ended without finishing.
pub(in crate::routines_view) fn last_run_failed(
    last_run: Option<hull_core::RoutineLastRun>,
) -> bool {
    last_run.is_some_and(|run| {
        matches!(
            run.state,
            hull_core::RoutineLastRunState::Failed | hull_core::RoutineLastRunState::Interrupted
        )
    })
}

pub(in crate::routines_view) fn render_last_run(
    last_run: Option<hull_core::RoutineLastRun>,
    routine_id: RoutineId,
    queued: bool,
    one_off: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let failed = !queued && last_run_failed(last_run);
    let (label, full_tooltip) = if queued {
        (
            "In progress".to_owned(),
            Some("This routine is queued or running.".to_owned()),
        )
    } else {
        last_run_display(last_run, Timestamp::now(), &TimeZone::system(), one_off)
    };
    div()
        .id(format!("routine-last-run-{routine_id}"))
        .w_full()
        .min_w_0()
        .child(
            div()
                .id(format!("routine-last-run-value-{routine_id}"))
                .text_size(px(META_SIZE))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .text_color(if failed {
                    theme.status_error
                } else if queued {
                    theme.status_waiting
                } else {
                    theme.text_muted
                })
                .child(label)
                .when_some(full_tooltip, |element, full| {
                    element.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                }),
        )
}

pub(super) fn series_finished(routine: &RoutineDefinition) -> bool {
    routine.recurrence.repeats() && routine.next_due.is_none()
}

pub(in crate::routines_view) fn status_label(routine: &RoutineDefinition) -> String {
    let status = if series_finished(routine) {
        "Finished"
    } else if routine.enabled {
        "Active"
    } else {
        "Paused"
    };
    let n = routine.runs_started;
    let unit = |count| if count == 1 { "run" } else { "runs" };
    match routine.recurrence.limit() {
        IntervalLimit::Never => status.to_owned(),
        IntervalLimit::Runs(total) => format!("{status} · {n} of {total} {}", unit(total)),
        IntervalLimit::Until(end) => format!(
            "{status} · until {}",
            end.as_utc()
                .to_zoned_datetime(interval::schedule_zone(Some(&routine.recurrence)))
                .strftime("%a, %b %-d %-I:%M %p")
        ),
    }
}

pub(in crate::routines_view) fn local_run_time(at: Timestamp) -> String {
    let local = at.as_utc().to_zoned_datetime(TimeZone::system());
    let now = jiff::ZonedDateTime::now();
    if local.date() == now.date() {
        local.strftime("Today %-I:%M %p").to_string()
    } else if local.year() == now.year() {
        local.strftime("%b %-d %-I:%M %p").to_string()
    } else {
        local.strftime("%b %-d, %Y %-I:%M %p").to_string()
    }
}

pub(in crate::routines_view) fn run_state(state: hull_core::RoutineLastRunState) -> &'static str {
    match state {
        hull_core::RoutineLastRunState::Ok => "Succeeded",
        hull_core::RoutineLastRunState::Failed => "Failed",
        hull_core::RoutineLastRunState::Interrupted => "Interrupted",
    }
}
