//! Routine labels: recurrence, time zone, next run and last run text.
use super::editor::weekly_pattern_label;
use super::*;

pub(in crate::routines_view) fn recurrence_label(recurrence: &hull_core::Recurrence) -> String {
    match recurrence {
        hull_core::Recurrence::OneOff { at } => {
            let at_utc = at.as_utc();
            format!(
                "One-time · {} {}",
                at_utc.with_timezone(&chrono::Local).format("%a %-I:%M %p"),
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

pub(in crate::routines_view) fn local_zone_label_at(
    at_utc: chrono::DateTime<chrono::Utc>,
) -> String {
    let system_zone = jiff::tz::TimeZone::system();
    let offset_seconds = at_utc
        .with_timezone(&chrono::Local)
        .offset()
        .local_minus_utc();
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

pub(in crate::routines_view) fn next_run_label(
    routine: &RoutineDefinition,
    preview: Option<&Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>>,
) -> String {
    let Some(preview) = preview else {
        return "Next run pending".to_owned();
    };
    let Ok(RoutineNextRunPreview::Stored {
        routine: preview_id,
        revision,
        due,
    }) = preview
    else {
        return next_run_fallback_label(preview).to_owned();
    };
    if *preview_id != routine.id || *revision != routine.revision {
        return "Refreshing next run…".to_owned();
    }
    if due.resolved_at.is_none() {
        return "Time unresolved".to_owned();
    }
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            let Some(resolved_at) = due.resolved_at else {
                return "No next run".to_owned();
            };
            let at_utc = resolved_at.as_utc();
            format!(
                "Next: {} {}",
                at_utc.with_timezone(&chrono::Local).format("%a %-I:%M %p"),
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

pub(in crate::routines_view) fn next_run_fallback_label(
    preview: &Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>,
) -> &'static str {
    match preview {
        Err(_) => "Next run unavailable",
        Ok(RoutineNextRunPreview::Missing) => "Routine unavailable",
        Ok(RoutineNextRunPreview::Disabled) => "Paused",
        Ok(RoutineNextRunPreview::Unavailable) => "Next run pending",
        Ok(RoutineNextRunPreview::Stored { due, .. }) if due.resolved_at.is_none() => {
            "Time unresolved"
        }
        Ok(RoutineNextRunPreview::Stored { .. }) => "Refreshing next run…",
    }
}

pub(in crate::routines_view) fn next_run_tooltip(
    routine: &RoutineDefinition,
    preview: Option<&Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>>,
) -> Option<String> {
    let preview = preview?;
    let reason = match preview {
        Err(crate::shell::runtime_data::ProjectLoadError::Busy) => {
            "The routine preview is busy. Use Retry to check again."
        }
        Err(
            crate::shell::runtime_data::ProjectLoadError::Runtime(_)
            | crate::shell::runtime_data::ProjectLoadError::TaskFailed(_),
        ) => "Hull could not load a schedule preview. Use Retry to check again.",
        Err(crate::shell::runtime_data::ProjectLoadError::ExecutorStopped) => {
            "The schedule preview stopped before it could finish. Use Retry to check again."
        }
        Ok(RoutineNextRunPreview::Missing) => "This routine no longer exists.",
        Ok(RoutineNextRunPreview::Disabled) => "This routine is paused.",
        Ok(RoutineNextRunPreview::Unavailable) => {
            "Hull could not determine a future occurrence for this schedule."
        }
        Ok(RoutineNextRunPreview::Stored {
            routine: preview_id,
            revision,
            due,
        }) if *preview_id != routine.id || *revision != routine.revision => {
            "This preview belongs to an earlier version of the routine."
        }
        Ok(RoutineNextRunPreview::Stored { due, .. }) if due.resolved_at.is_none() => {
            "The scheduled local time does not resolve in its time zone."
        }
        Ok(RoutineNextRunPreview::Stored { .. }) => return None,
    };
    Some(reason.to_owned())
}
pub(in crate::routines_view) fn last_run_display<Tz: chrono::TimeZone>(
    last_run: Option<hull_runtime::RoutineLastRun>,
    now: Timestamp,
    timezone: &Tz,
) -> (String, Option<String>)
where
    Tz::Offset: std::fmt::Display,
{
    let Some(last_run) = last_run else {
        return ("Not run yet".to_owned(), None);
    };
    let state = match last_run.state {
        hull_runtime::RoutineLastRunState::Ok => "Succeeded",
        hull_runtime::RoutineLastRunState::Failed => "Failed",
        hull_runtime::RoutineLastRunState::Uncertain => "Outcome uncertain",
    };
    let formatted = format_local_timestamp(last_run.at, now, timezone);
    (
        format!("{state} · {}", formatted.compact),
        Some(format!("{state} · {}", formatted.full)),
    )
}

pub(in crate::routines_view) fn one_off_last_run_display<Tz: chrono::TimeZone>(
    last_run: Option<hull_runtime::RoutineLastRun>,
    now: Timestamp,
    timezone: &Tz,
) -> (String, Option<String>)
where
    Tz::Offset: std::fmt::Display,
{
    let (label, tooltip) = last_run_display(last_run, now, timezone);
    if last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Ok) {
        let time = label.strip_prefix("Succeeded · ").unwrap_or(&label);
        (format!("Ran {time}"), tooltip)
    } else {
        (label, tooltip)
    }
}

pub(in crate::routines_view) fn render_last_run(
    last_run: Option<hull_runtime::RoutineLastRun>,
    routine_id: RoutineId,
    compact: bool,
    queued: bool,
    one_off: bool,
    theme: &Theme,
) -> impl IntoElement {
    let failed = !queued
        && last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Failed);
    let uncertain = !queued
        && last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Uncertain);
    let run_label = if queued {
        Some("Run status")
    } else if one_off && last_run.is_some() {
        None
    } else if uncertain {
        Some("Latest run")
    } else {
        Some("Last run")
    };
    let (label, full_tooltip) = if queued {
        (
            "Queued".to_owned(),
            Some("Run now was accepted. The row updates when the run completes.".to_owned()),
        )
    } else if one_off {
        one_off_last_run_display(last_run, Timestamp::now(), &chrono::Local)
    } else {
        last_run_display(last_run, Timestamp::now(), &chrono::Local)
    };
    let mut element = div()
        .id(format!("routine-last-run-{routine_id}"))
        .when(compact, gpui::Styled::w_full)
        .when(!compact, gpui::Styled::w_auto)
        .flex_shrink_0()
        .flex()
        .when(compact, |element| {
            element.items_center().gap(px(spacing::SM))
        })
        .when(!compact, |element| {
            element.flex_col().gap(px(spacing::XXXS))
        });
    if let Some(run_label) = run_label {
        element = element.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child(run_label),
        );
    }
    if compact && run_label.is_some() {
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
            } else if uncertain || queued {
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

pub(in crate::routines_view) fn weekday_label(monday_one_offset: i8) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .get(usize::try_from(monday_one_offset - 1).unwrap_or_default())
        .copied()
        .unwrap_or("Day")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, ContentHash, MissedRunPolicy, PinnedRoutineWork, ProjectRelativePath,
        Recurrence, RoutineId, RoutineRevision, Scope, SeatId, SourceRevision,
    };

    #[test]
    fn missing_preview_uses_pending_label() {
        let path = ProjectRelativePath::new("project/routine.json").expect("routine path");
        let routine = RoutineDefinition {
            id: RoutineId::new(),
            revision: RoutineRevision::FIRST,
            scope: Scope::new(ProjectId::new(), None, None).expect("routine scope"),
            target: SeatId::new(),
            work: PinnedRoutineWork {
                outcome: "Routine".to_owned(),
                done_condition: "Verified".to_owned(),
                payload: ArtifactRef {
                    path: path.clone(),
                    content_hash: ContentHash::sha256(b"routine"),
                    media_type: Some("application/json".to_owned()),
                },
                source_revision: SourceRevision::new(path, ContentHash::sha256(b"routine")),
            },
            recurrence: Recurrence::OneOff {
                at: Timestamp::now(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };

        assert_eq!(next_run_label(&routine, None), "Next run pending");
    }
}
