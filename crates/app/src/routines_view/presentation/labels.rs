//! Routine labels: recurrence, time zone, next run and last run text.
use super::editor::weekly_pattern_label;
use super::*;
use jiff::tz::TimeZone;

pub(in crate::routines_view) fn recurrence_label(recurrence: &hull_core::Recurrence) -> String {
    match recurrence {
        hull_core::Recurrence::OneOff { at } => {
            let at_utc = at.as_utc();
            format!(
                "One-time · {} {}",
                at_utc.to_zoned(TimeZone::system()).strftime("%a %-I:%M %p"),
                local_zone_label_at(at_utc)
            )
        }
        hull_core::Recurrence::Daily { at_local, zone } => {
            let schedule = format!("Daily {}", clock_label(at_local.hour(), at_local.minute()));
            append_zone_label(&schedule, zone.name())
        }
        hull_core::Recurrence::Weekly {
            weekdays,
            at_local,
            zone,
        } => {
            let schedule = format!(
                "{} {}",
                weekly_pattern_label(weekdays),
                clock_label(at_local.hour(), at_local.minute())
            );
            append_zone_label(&schedule, zone.name())
        }
    }
}

pub(in crate::routines_view) fn append_zone_label(schedule: &str, zone: &str) -> String {
    format!("{schedule} {}", short_zone_label(zone))
}

pub(in crate::routines_view) fn local_zone_label_at(at_utc: jiff::Timestamp) -> String {
    let system_zone = TimeZone::system();
    let offset_seconds = at_utc.to_zoned(system_zone.clone()).offset().seconds();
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

pub(in crate::routines_view) fn next_run_label(routine: &RoutineDefinition) -> String {
    let Some(due) = routine.next_due.as_ref() else {
        return "Next run pending".to_owned();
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
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            let at_utc = resolved_at.as_utc();
            format!(
                "Next: {} {}",
                at_utc.to_zoned(TimeZone::system()).strftime("%a %-I:%M %p"),
                local_zone_label_at(at_utc)
            )
        }
        NominalScheduledOccurrenceKey::Recurring {
            local, zone_name, ..
        } => {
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
    let state = match last_run.state {
        hull_core::RoutineLastRunState::Ok => "Succeeded",
        hull_core::RoutineLastRunState::Failed => "Failed",
    };
    let (compact, full) = crate::format::format_local_timestamp(last_run.at, now, timezone);
    let label = if one_off && last_run.state == hull_core::RoutineLastRunState::Ok {
        format!("Ran {compact}")
    } else {
        format!("{state} · {compact}")
    };
    (label, Some(format!("{state} · {full}")))
}

pub(in crate::routines_view) fn render_last_run(
    last_run: Option<hull_core::RoutineLastRun>,
    routine_id: RoutineId,
    queued: bool,
    one_off: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let failed =
        !queued && last_run.is_some_and(|run| run.state == hull_core::RoutineLastRunState::Failed);
    let run_label = if queued {
        Some("Run status")
    } else if one_off && last_run.is_some() {
        None
    } else {
        Some("Last run")
    };
    let (label, full_tooltip) = if queued {
        (
            "Waiting".to_owned(),
            Some("Run now is waiting. The row updates when the run completes.".to_owned()),
        )
    } else {
        last_run_display(last_run, Timestamp::now(), &TimeZone::system(), one_off)
    };
    let mut element = div()
        .id(format!("routine-last-run-{routine_id}"))
        .w_full()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(spacing::XXS + spacing::XXXS));
    let icon = if queued {
        None
    } else {
        last_run.map(|run| match run.state {
            hull_core::RoutineLastRunState::Ok => gpui_kit::assets::IconName::CircleCheck,
            hull_core::RoutineLastRunState::Failed => gpui_kit::assets::IconName::CircleX,
        })
    };
    element = element.child(
        div()
            .size(px(crate::theme::INLINE_ICON_SIZE))
            .flex_shrink_0()
            .children(icon.map(|icon| {
                gpui_component::Icon::new(icon)
                    .size(px(crate::theme::INLINE_ICON_SIZE))
                    .text_color(if failed {
                        theme.status_error
                    } else {
                        theme.text_muted
                    })
            })),
    );
    if let Some(run_label) = run_label {
        element = element.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child(run_label),
        );
    }
    if run_label.is_some() {
        element = element.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child("·"),
        );
    }
    element.child(
        div()
            .id(format!("routine-last-run-value-{routine_id}"))
            .text_size(px(META_SIZE))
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
