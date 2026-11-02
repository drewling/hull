use super::*;
use hull_core::Actor;
use hull_runtime::{ProjectRecentlyDoneCompletion, ProjectRecentlyDoneItem, WorkSnapshot};

pub(super) fn recently_done_detail(
    model: &ProjectHomeModel,
    return_focus: &gpui::FocusHandle,
    detail_focus: &gpui::FocusHandle,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let Some(item) = model.opened_recently_done.as_ref() else {
        return div().into_any_element();
    };
    let project = model.project;
    let detail_state = model.recently_done_detail.as_ref();
    let refreshing = model.recently_done_detail_refreshing;
    let item_is_listed = matches!(&model.recently_done, ProjectHomeSection::Ready(snapshot) if snapshot.items.iter().any(|listed| listed == item));
    let weak_key = shell.clone();
    let weak_retry = shell.clone();
    let focus_key = return_focus.clone();
    let detail_focus = detail_focus.clone();
    let dismissal_focus = detail_focus.clone();
    let accepted_at = local_timestamp(item.accepted_at);

    let mut detail = div()
        .track_focus(&detail_focus)
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            let key = event.keystroke.key.to_ascii_lowercase();
            let is_back_shortcut =
                cx.try_global::<crate::keymap::KeymapState>()
                    .is_some_and(|state| {
                        crate::keymap::matches_state(
                            event,
                            crate::keymap::ActionId::BackToRecentlyDone,
                            state,
                        )
                    });
            let dismisses_detail = key == "escape"
                || is_back_shortcut
                || (matches!(key.as_str(), "enter" | "space")
                    && dismissal_focus.is_focused(window));
            if dismisses_detail {
                close_recently_done_detail(&weak_key, &focus_key, window, cx);
                window.prevent_default();
            }
        })
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(back_button(shell.clone(), return_focus.clone()))
        .child(
            div()
                .text_size(px(PAGE_TITLE_SIZE))
                .line_height(px(PAGE_TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(item.title.clone()),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(div().size(px(8.)).rounded_full().bg(theme.status_running))
                .child(format!("Accepted on {accepted_at}")),
        )
        .child(accepted_outcome_section(item, theme));

    if !item_is_listed {
        detail = detail.child(status_note(
            "This accepted item is no longer in the latest Recently done list.",
            theme,
        ));
    }

    if let Some(snapshot) = detail_state.and_then(|state| match state {
        ProjectHomeSection::Ready(snapshot) => Some(snapshot),
        _ => None,
    }) && let Some(message) = stale_message(item, snapshot)
    {
        detail = detail.child(status_note(&message, theme));
    }
    if refreshing {
        detail = detail.child(status_note(
            "Checking whether the accepted work has changed. The report below remains tied to this acceptance.",
            theme,
        ));
    }

    detail
        .child(report_section(
            item,
            project,
            &model.seats,
            detail_state,
            refreshing,
            theme,
            weak_retry,
        ))
        .into_any_element()
}

fn back_button(
    shell: gpui::WeakEntity<AppShell>,
    return_focus: gpui::FocusHandle,
) -> impl IntoElement {
    Button::new("recently-done-back")
        .text()
        .small()
        .ghost()
        .w_full()
        .px(px(0.))
        .tab_stop(true)
        .accessibility_label("Back to Recently done")
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_start()
                .gap(px(spacing::XS))
                .child(Icon::new(IconName::ChevronLeft).xsmall())
                .child("Back to Recently done"),
        )
        .on_click(move |_, window, cx| {
            close_recently_done_detail(&shell, &return_focus, window, cx);
        })
}

fn accepted_outcome_section(item: &ProjectRecentlyDoneItem, theme: &Theme) -> impl IntoElement {
    let authored_outcome = if item.accepted_outcome.trim().is_empty() {
        "No outcome description was recorded.".to_owned()
    } else {
        item.accepted_outcome.clone()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(META_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child("Outcome you accepted"),
        )
        .child(
            div()
                .min_w_0()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text)
                .child(authored_outcome),
        )
}

fn report_section(
    item: &ProjectRecentlyDoneItem,
    project: hull_core::ProjectId,
    seats: &ProjectHomeSection<Vec<crate::project_home::ProjectHomeSeat>>,
    detail_state: Option<&ProjectHomeSection<WorkSnapshot>>,
    refreshing: bool,
    theme: &Theme,
    weak_retry: gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let report = item.completion.as_ref();
    let actor = report.map(|completion| {
        actor_label(completion.actor, |seat_id| match seats {
            ProjectHomeSection::Ready(seats) => seats
                .iter()
                .find(|seat| seat.view.seat == seat_id)
                .map(|seat| seat.view.display_name.clone()),
            ProjectHomeSection::Loading | ProjectHomeSection::Failed(_) => None,
        })
    });
    let declared_at = report.map(|completion| local_timestamp(completion.declared_at));
    let mut report_section = div()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .border_t_1()
        .border_color(theme.border)
        .pt(px(spacing::MD))
        .child(
            div()
                .text_size(px(META_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child("Seat completion report"),
        );
    if let Some(report) = report {
        let actor = actor.unwrap_or_else(|| "the responsible seat".to_owned());
        let declared_at = declared_at.unwrap_or_default();
        report_section = report_section
            .child(
                div()
                    .min_w_0()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text)
                    .child(report.result.clone()),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!("Declared by {actor} on {declared_at}")),
            );
        if !report.current {
            report_section = report_section.child(status_note(
                "This report is from an earlier work revision than the one accepted.",
                theme,
            ));
        }
        report_section = report_section.child(evidence_content(
            item,
            project,
            detail_state,
            refreshing,
            theme,
            weak_retry,
        ));
    } else {
        report_section = report_section.child(status_note(
            "No seat completion report was recorded for this accepted item.",
            theme,
        ));
        report_section = report_section.child(evidence_content(
            item,
            project,
            detail_state,
            refreshing,
            theme,
            weak_retry,
        ));
    }
    report_section
}

fn evidence_content(
    item: &ProjectRecentlyDoneItem,
    project: hull_core::ProjectId,
    detail_state: Option<&ProjectHomeSection<WorkSnapshot>>,
    refreshing: bool,
    theme: &Theme,
    weak_retry: gpui::WeakEntity<AppShell>,
) -> AnyElement {
    match detail_state {
        None | Some(ProjectHomeSection::Loading) => div()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child("Loading the saved work record…")
            .into_any_element(),
        Some(ProjectHomeSection::Failed(_)) => {
            let weak = weak_retry;
            div()
                .flex()
                .items_center()
                .gap(px(spacing::SM))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Could not verify the saved work record. Try again."),
                )
                .child(
                    Button::new("recently-done-retry")
                        .small()
                        .ghost()
                        .label("Retry")
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, start_load);
                        }),
                )
                .into_any_element()
        }
        Some(ProjectHomeSection::Ready(_)) if item.completion.is_none() => {
            status_note("No saved evidence is linked to this accepted item.", theme)
                .into_any_element()
        }
        Some(ProjectHomeSection::Ready(snapshot)) => {
            if !completion_matches(item, project, snapshot) {
                return status_note(
                    "Saved evidence could not be verified against this accepted report, so it is hidden.",
                    theme,
                )
                .into_any_element();
            }
            let Some(completion) = snapshot.completion.as_ref() else {
                return status_note(
                    "The current work record has no matching completion report.",
                    theme,
                )
                .into_any_element();
            };
            if completion.evidence.is_empty() {
                return div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No evidence was attached to this completion report.")
                    .into_any_element();
            }
            let mut rows = div().flex().flex_col().gap(px(spacing::XS));
            for artifact in &completion.evidence {
                let mut row = h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .child(
                        Icon::new(IconName::File)
                            .xsmall()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(artifact.path.as_str().to_owned()),
                    );
                if let Some(media_type) = &artifact.media_type {
                    row = row.child(
                        div()
                            .flex_none()
                            .text_color(theme.text_faint)
                            .child(media_type.clone()),
                    );
                }
                rows = rows.child(row);
            }
            if refreshing {
                rows = rows.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Verifying this report against the latest work record…"),
                );
            }
            rows.into_any_element()
        }
    }
}

fn completion_matches(
    item: &ProjectRecentlyDoneItem,
    project: hull_core::ProjectId,
    snapshot: &WorkSnapshot,
) -> bool {
    let Some(row_completion) = item.completion.as_ref() else {
        return false;
    };
    let Some(acceptance) = snapshot.acceptance.as_ref() else {
        return false;
    };
    let Some(completion) = snapshot.completion.as_ref() else {
        return false;
    };
    snapshot.task == item.task
        && snapshot.scope.project() == project
        && acceptance_matches(
            item,
            acceptance.revision,
            &acceptance.accepted_at,
            acceptance.outcome_revision,
        )
        && linked_completion_matches(
            row_completion,
            completion.revision,
            completion.actor,
            &completion.result,
            &completion.declared_at,
            completion.accepted,
        )
}

fn acceptance_matches(
    item: &ProjectRecentlyDoneItem,
    revision: u64,
    accepted_at: &hull_core::Timestamp,
    outcome_revision: Option<u64>,
) -> bool {
    revision == item.accepted_revision
        && accepted_at == &item.accepted_at
        && outcome_revision
            == item
                .completion
                .as_ref()
                .map(|completion| completion.revision)
}

fn linked_completion_matches(
    row: &ProjectRecentlyDoneCompletion,
    completion_revision: u64,
    completion_actor: Actor,
    completion_result: &str,
    declared_at: &hull_core::Timestamp,
    completion_accepted: bool,
) -> bool {
    completion_revision == row.revision
        && completion_actor == row.actor
        && completion_result == row.result
        && declared_at == &row.declared_at
        && completion_accepted
}

fn stale_message(item: &ProjectRecentlyDoneItem, snapshot: &WorkSnapshot) -> Option<String> {
    if snapshot
        .acceptance
        .as_ref()
        .is_some_and(|acceptance| acceptance.revision > item.accepted_revision)
    {
        Some("A later revision has been accepted. This detail remains tied to the earlier acceptance.".to_owned())
    } else if snapshot.revision > item.accepted_revision {
        Some("Work has changed since this acceptance. This report is not a report for the current revision.".to_owned())
    } else if item
        .completion
        .as_ref()
        .is_some_and(|completion| !completion.current)
    {
        Some(
            "The linked completion report is from an earlier work revision than the one accepted."
                .to_owned(),
        )
    } else {
        None
    }
}

fn actor_label(
    actor: Actor,
    seat_name: impl FnOnce(hull_core::SeatId) -> Option<String>,
) -> String {
    match actor {
        Actor::Seat(seat_id) => seat_name(seat_id).unwrap_or_else(|| "a seat".to_owned()),
        Actor::User => "you".to_owned(),
        Actor::System => "Hull".to_owned(),
    }
}

fn local_timestamp(timestamp: hull_core::Timestamp) -> String {
    timestamp
        .as_utc()
        .with_timezone(&chrono::Local)
        .format("%b %-d, %-I:%M %p")
        .to_string()
}

fn status_note(message: &str, theme: &Theme) -> impl IntoElement {
    div()
        .min_w_0()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(message.to_owned())
}

pub(super) fn start_load(shell: &mut AppShell, cx: &mut Context<AppShell>) {
    let Some((project, item, refreshing)) = shell.project_home.as_ref().and_then(|home| {
        home.opened_recently_done.as_ref().map(|item| {
            (
                home.project,
                item.clone(),
                home.recently_done_detail_refreshing,
            )
        })
    }) else {
        return;
    };
    drop(shell.recently_done_detail_task.take());
    shell.recently_done_detail_request_epoch =
        shell.recently_done_detail_request_epoch.wrapping_add(1);
    let request_epoch = shell.recently_done_detail_request_epoch;
    if !refreshing && let Some(home) = shell.project_home.as_mut() {
        home.recently_done_detail = Some(ProjectHomeSection::Loading);
    }
    let Some(data) = shell
        .runtime_data
        .clone()
        .filter(|data| data.project() == project)
    else {
        if let Some(home) = shell.project_home.as_mut() {
            home.recently_done_detail = Some(ProjectHomeSection::Failed(
                ProjectLoadError::ExecutorStopped,
            ));
            home.recently_done_detail_refreshing = false;
        }
        cx.notify();
        return;
    };
    let task_id = item.task;
    let task = cx.spawn(async move |this, cx| {
        let result = data.work_snapshot(task_id).await;
        let _ = this.update(cx, |shell, cx| {
            if shell.recently_done_detail_request_epoch != request_epoch {
                return;
            }
            let Some(home) = shell.project_home.as_mut().filter(|home| {
                home.project == project
                    && home
                        .opened_recently_done
                        .as_ref()
                        .is_some_and(|opened| *opened == item)
            }) else {
                return;
            };
            home.recently_done_detail = Some(match result {
                Ok(snapshot) if snapshot.task == task_id && snapshot.scope.project() == project => {
                    ProjectHomeSection::Ready(snapshot)
                }
                Ok(_) => ProjectHomeSection::Failed(ProjectLoadError::ExecutorStopped),
                Err(error) => ProjectHomeSection::Failed(error),
            });
            home.recently_done_detail_refreshing = false;
            cx.notify();
        });
    });
    shell.recently_done_detail_task = Some(task);
    cx.notify();
}

pub(super) fn refresh_if_changed(shell: &mut AppShell, cx: &mut Context<AppShell>) {
    let Some(home) = shell.project_home.as_mut() else {
        return;
    };
    if !home.recently_done_detail_needs_refresh() {
        return;
    }
    if matches!(
        home.recently_done_detail,
        Some(ProjectHomeSection::Ready(_))
    ) {
        home.recently_done_detail_refreshing = true;
    } else {
        home.recently_done_detail = Some(ProjectHomeSection::Loading);
        home.recently_done_detail_refreshing = false;
    }
    start_load(shell, cx);
}

fn close_recently_done_detail(
    shell: &gpui::WeakEntity<AppShell>,
    return_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let focus = return_focus.clone();
    let _ = shell.update(cx, |shell, cx| {
        if let Some(home) = shell.project_home.as_mut() {
            home.opened_recently_done = None;
            home.recently_done_detail = None;
            home.recently_done_detail_refreshing = false;
        }
        shell.recently_done_detail_request_epoch =
            shell.recently_done_detail_request_epoch.wrapping_add(1);
        drop(shell.recently_done_detail_task.take());
        cx.notify();
        cx.on_next_frame(window, move |_, window, cx| {
            focus.focus(window, cx);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::{acceptance_matches, actor_label, linked_completion_matches};
    use hull_core::{Actor, SeatId, TaskId, Timestamp};
    use hull_runtime::{ProjectRecentlyDoneCompletion, ProjectRecentlyDoneItem};

    #[test]
    fn completion_actor_uses_current_seat_name_and_honest_fallbacks() {
        let seat = SeatId::new();
        assert_eq!(
            actor_label(Actor::Seat(seat), |id| (id == seat)
                .then(|| "Build Seat".to_owned())),
            "Build Seat"
        );
        assert_eq!(actor_label(Actor::Seat(seat), |_| None), "a seat");
        assert_eq!(actor_label(Actor::User, |_| None), "you");
        assert_eq!(actor_label(Actor::System, |_| None), "Hull");
    }

    #[test]
    fn completion_evidence_requires_the_exact_accepted_report_link() {
        let actor = Actor::Seat(SeatId::new());
        let accepted_at = Timestamp::now();
        let declared_at = Timestamp::now();
        let item = ProjectRecentlyDoneItem {
            task: TaskId::new(),
            title: "Reviewed task".to_owned(),
            accepted_outcome: "The authored outcome".to_owned(),
            accepted_revision: 12,
            accepted_at,
            completion: Some(ProjectRecentlyDoneCompletion {
                revision: 11,
                result: "Completed result".to_owned(),
                actor,
                declared_at,
                current: true,
            }),
        };
        let row = item.completion.as_ref().expect("test completion");

        assert!(acceptance_matches(&item, 12, &accepted_at, Some(11)));
        assert!(!acceptance_matches(&item, 13, &accepted_at, Some(11)));
        assert!(!acceptance_matches(&item, 12, &Timestamp::now(), Some(11)));
        assert!(!acceptance_matches(&item, 12, &accepted_at, Some(10)));
        assert!(linked_completion_matches(
            row,
            11,
            actor,
            "Completed result",
            &declared_at,
            true
        ));
        assert!(!linked_completion_matches(
            row,
            10,
            actor,
            "Completed result",
            &declared_at,
            true
        ));
        assert!(!linked_completion_matches(
            row,
            11,
            Actor::Seat(SeatId::new()),
            "Completed result",
            &declared_at,
            true,
        ));
        assert!(!linked_completion_matches(
            row,
            11,
            actor,
            "Different result",
            &declared_at,
            true
        ));
        assert!(!linked_completion_matches(
            row,
            11,
            actor,
            "Completed result",
            &Timestamp::now(),
            true
        ));
        assert!(!linked_completion_matches(
            row,
            11,
            actor,
            "Completed result",
            &declared_at,
            false
        ));
    }
}
