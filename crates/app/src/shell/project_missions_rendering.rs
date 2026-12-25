//! Project home's Missions: a row expands to its tasks, and its menu deletes the mission.

use super::project_home_rendering::{ProjectHomeViewInput, project_home_section};
use super::{
    AppShell, BODY_SIZE, META_SIZE, ProjectHomeModel, ProjectHomeRow, ProjectHomeSection, spacing,
};
use crate::components::{
    ActionSize, ActionVariant, ListRow, action_button, error_state_with_button, row_list,
};
use crate::hull_row::HullRow;
use crate::theme::{ActiveHullTheme as _, ICON_SIZE};
use gpui::{
    AnyElement, App, Context, FocusHandle, IntoElement, ParentElement, Styled, WeakEntity, Window,
    div, prelude::FluentBuilder, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{Disableable as _, WindowExt as _};
use hull_core::{MissionId, MissionTaskState, ProjectMission, ProjectMissionTask};

/// Which mission rows are open, and what a delete is doing.
#[derive(Clone, Default)]
pub(super) struct MissionRows {
    pub(super) expanded: std::collections::HashSet<MissionId>,
    pub(super) deleting: Option<MissionId>,
    pub(super) delete_failed: Option<MissionId>,
}

pub(super) fn project_home_missions(
    model: &ProjectHomeModel,
    input: &ProjectHomeViewInput<'_>,
    shell: &WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let tree = match &model.mission_tree {
        ProjectHomeSection::Ready(tree) if !tree.missions.is_empty() => tree,
        ProjectHomeSection::Failed(_) => return Some(missions_error(model, shell, cx)),
        _ => return None,
    };
    let mut rows = Vec::new();
    for mission in &tree.missions {
        rows.push(mission_row(mission, model, input, shell, window, cx)?);
    }
    let intro = div()
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child("A goal your lead splits into tasks and works until it is done.");
    let list = row_list(rows, Some(input.scroll), window, cx);
    let content = div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(intro)
        .child(list);
    Some(project_home_section("Missions", content, cx).into_any_element())
}

fn missions_error(model: &ProjectHomeModel, shell: &WeakEntity<AppShell>, cx: &App) -> AnyElement {
    let shell = shell.clone();
    let (selection, read) = (model.selection, model.mission_tree_read);
    let root_blocked = !matches!(
        model.root_recovery_issue,
        None | Some(crate::runtime_data::ProjectRecoveryIssue::ContextUnavailable)
    );
    let retry = action_button(
        "retry-project-mission-tree",
        ActionVariant::Default,
        ActionSize::Small,
    )
    .label("Retry")
    .disabled(root_blocked)
    .on_click(move |_, _, cx| {
        // The view or window may already be closed.
        shell
            .update(cx, |shell, cx| {
                shell.retry_project_mission_tree(selection, read, cx)
            })
            .ok();
    });
    let error = error_state_with_button(
        "retry-project-mission-tree".into(),
        "Couldn't load missions",
        retry,
        cx,
    );
    project_home_section("Missions", error, cx).into_any_element()
}

fn mission_row(
    mission: &ProjectMission,
    model: &ProjectHomeModel,
    input: &ProjectHomeViewInput<'_>,
    shell: &WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut App,
) -> Option<ListRow> {
    let id = mission.id;
    let row = ProjectHomeRow::Mission(id);
    let focus = input.row_focus.get(&row)?;
    let expanded = input.missions.expanded.contains(&id);
    let failed = input.missions.delete_failed == Some(id);
    let total = mission.tasks.len();
    let done = mission
        .tasks
        .iter()
        .filter(|task| task.state == MissionTaskState::Done)
        .count();
    let moved = mission
        .tasks
        .iter()
        .filter_map(|task| task.moved_at)
        .max_by_key(|at| at.as_utc());
    let status = [
        (mission.needs_you_count > 0)
            .then(|| format!("{} waiting on you", mission.needs_you_count)),
        (total > 0).then(|| format!("{done} of {total} done")),
        moved.map(crate::format::short_date),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let state = if expanded { "expanded" } else { "collapsed" };
    let label = format!("{}, {status}, {state}", mission.name);
    let menu = {
        let shell = shell.clone();
        let name = mission.name.clone();
        let working = mission
            .tasks
            .iter()
            .any(|task| task.state == MissionTaskState::Working);
        crate::components::quiet_icon_action(
            format!("mission-actions-{id}"),
            gpui_component::IconName::Ellipsis,
            ("Mission actions", format!("Actions for {}", mission.name)),
            cx,
        )
        .disabled(input.missions.deleting.is_some())
        .dropdown_menu(move |menu, _, _| {
            let shell = shell.clone();
            let name = name.clone();
            menu.item(
                PopupMenuItem::new("Delete")
                    .danger()
                    .on_click(move |_, window, cx| {
                        shell
                            .update(cx, |shell, cx| {
                                shell.confirm_delete_mission(id, &name, working, window, cx)
                            })
                            .ok();
                    }),
            )
        })
    };
    let chevron = div().text_color(cx.hull_theme().text_muted).child(
        crate::components::DisclosureChevron::new(
            format!("mission-chevron-{id}"),
            expanded,
            ICON_SIZE,
        ),
    );
    let view = input.view.clone();
    let below = (expanded || failed).then(|| {
        let theme = cx.hull_theme();
        let mut below = div()
            .flex()
            .flex_col()
            // Lines up with the title, past the row's padding and chevron.
            .pl(px(spacing::MD + ICON_SIZE + spacing::SM))
            .pr(px(spacing::MD))
            .pb(px(spacing::SM));
        if failed {
            below = below.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child("Couldn't delete this mission. Try again."),
            );
        }
        if expanded {
            below = below.children(
                mission
                    .done_condition
                    .as_ref()
                    .filter(|condition| !condition.trim().is_empty())
                    .map(|condition| {
                        div()
                            .py(px(spacing::XXS))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!("Done when {condition}"))
                    }),
            );
            if mission.tasks.is_empty() {
                below = below.child(
                    div()
                        .py(px(spacing::XXS))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("No tasks yet."),
                );
            }
            for task in &mission.tasks {
                below = below.child(task_row(task, model, input, shell, window, cx));
            }
        }
        below
    });
    let row = ListRow::new(format!("project-home-mission-{id}"), mission.name.clone())
        .label(label)
        .subtitle(mission.goal.clone().filter(|goal| !goal.trim().is_empty()))
        .icon(chevron)
        .detail(status)
        .pinned_action(menu)
        .muted(mission.is_finished())
        .focus(focus)
        .on_click(move |_, cx| {
            // The view or window may already be closed.
            view.update(cx, |view, cx| view.open(row, cx)).ok();
        });
    Some(match below {
        Some(below) => row.below(below),
        None => row,
    })
}

/// A task opens its result, else its seat's chat; with neither it does nothing.
fn task_row(
    task: &ProjectMissionTask,
    model: &ProjectHomeModel,
    input: &ProjectHomeViewInput<'_>,
    shell: &WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let status = match task.state {
        MissionTaskState::Done => task.moved_at.map_or_else(
            || "Done".to_owned(),
            |at| format!("Done {}", crate::format::short_date(at)),
        ),
        MissionTaskState::Working => "Working".to_owned(),
        MissionTaskState::WaitingOnYou => "Waiting on you".to_owned(),
        MissionTaskState::Failed => "Failed".to_owned(),
        MissionTaskState::NotStarted => "Not started".to_owned(),
    };
    let theme = cx.hull_theme();
    let id = format!("mission-task-{}", task.id);
    let mut row = HullRow::new(gpui::SharedString::from(id.clone()))
        .accessibility_label(
            [
                Some(task.title.as_str()),
                task.owner_name.as_deref(),
                Some(&status),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", "),
        )
        .w_full()
        .items_center()
        .gap(px(spacing::SM))
        .py(px(spacing::XXS))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::SM))
                .child(
                    div()
                        .truncate()
                        .text_size(px(BODY_SIZE))
                        .child(task.title.clone()),
                )
                .children(task.owner_name.clone().map(|name| {
                    div()
                        .flex_none()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(name)
                })),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(status),
        );
    let seat = task.owner.filter(|owner| {
        matches!(&model.seats, ProjectHomeSection::Ready(seats)
            if seats.iter().any(|seat| seat.view.seat == *owner))
    });
    let result = task.result.clone().zip(input.completed_results.cloned());
    if result.is_none() && seat.is_none() {
        return row.interaction_feedback(false).into_any_element();
    }
    let focus: FocusHandle = window
        .use_keyed_state(gpui::SharedString::from(id.clone()), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    let was_focused = window
        .use_keyed_state(
            gpui::SharedString::from(format!("{id}-reveal")),
            cx,
            |_, _| std::rc::Rc::<std::cell::Cell<bool>>::default(),
        )
        .read(cx)
        .clone();
    let reveal =
        crate::components::reveal_focused(input.scroll.clone(), focus.clone(), was_focused);
    let shell = shell.clone();
    let back = focus.clone();
    row = row
        .hover_background(theme.hover)
        .cursor_pointer()
        .track_focus(&focus)
        .on_click(move |_, window, cx| {
            if let Some((item, results)) = &result {
                results.update(cx, |results, cx| {
                    results.open_item(item.clone(), Some(back.clone()), window, cx)
                });
            } else if let Some(seat) = seat {
                // The view or window may already be closed.
                shell
                    .update(cx, |shell, cx| shell.open_seat(seat, None, window, cx))
                    .ok();
            }
        });
    // A task reached by Tab scrolls into view like any other row.
    gpui_component::ElementExt::on_prepaint(div().child(row), reveal).into_any_element()
}

impl AppShell {
    fn confirm_delete_mission(
        &mut self,
        mission: MissionId,
        name: &str,
        working: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::dialogs::WindowDialogExt as _;
        let shell = cx.weak_entity();
        let text = format!(
            "“{name}” and its unfinished tasks are removed. Finished results and chats stay."
        );
        window.open_owned_dialog(cx, move |dialog, _, app| {
            let shell = shell.clone();
            dialog
                .title("Delete mission?")
                .width(px(crate::components::STANDARD_DIALOG_WIDTH))
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .child(text.clone())
                        .when(working, |body| {
                            body.child("Work is still running and will stop.")
                        }),
                )
                .footer(
                    crate::components::dialog_footer(app)
                        .child(crate::components::dialog_close_action("Cancel", false))
                        .child(
                            action_button(
                                "confirm-delete-mission",
                                ActionVariant::Destructive,
                                ActionSize::Default,
                            )
                            .label(if working { "Stop and delete" } else { "Delete" })
                            .on_click(move |_, window, app| {
                                window.close_dialog(app);
                                shell
                                    .update(app, |shell, cx| {
                                        shell.delete_mission(mission, window, cx)
                                    })
                                    .ok();
                            }),
                        ),
                )
        });
    }

    fn delete_mission(&mut self, mission: MissionId, window: &Window, cx: &mut Context<Self>) {
        let Some(data) = &self.runtime_data else {
            return;
        };
        let (host, project) = (data.host_data(), data.project());
        self.project_home_view.update(cx, |view, cx| {
            view.missions.deleting = Some(mission);
            view.missions.delete_failed = None;
            cx.notify();
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = host
                .submit_project_command(move |runtime| async move {
                    runtime.delete_mission(project, mission).await
                })
                .await;
            // The window may have closed.
            this.update_in(cx, |shell, window, cx| {
                shell.project_home_view.update(cx, |view, cx| {
                    view.missions.deleting = None;
                    view.missions.delete_failed = result.is_err().then_some(mission);
                    cx.notify();
                });
                if let Err(error) = &result {
                    tracing::warn!(%error, "could not delete mission");
                } else {
                    // The focused row is about to go.
                    shell
                        .project_home_view
                        .read(cx)
                        .title_focus
                        .clone()
                        .focus(window, cx);
                }
                shell.request_project_home_load(cx);
            })
            .ok();
        })
        .detach();
    }
}
