#[allow(clippy::wildcard_imports)]
use super::*;
use gpui_component::Selectable;
use gpui_component::menu::DropdownMenu;

#[derive(Clone, Copy)]
pub(super) struct ProjectMenuPresentation<'a> {
    pub(super) project_id: ProjectId,
    pub(super) active: bool,
    pub(super) command_busy: bool,
    pub(super) open_menu: Option<ProjectId>,
    pub(super) selected: bool,
    pub(super) row_group: &'a str,
    pub(super) reorder_position: ProjectPosition,
    pub(super) root: Option<&'a std::path::Path>,
}

#[derive(Clone, Copy)]
pub(super) struct ProjectMenuActions {
    project_id: ProjectId,
    active: bool,
    command_busy: bool,
    reorder_position: ProjectPosition,
    has_root: bool,
}

impl ProjectMenuPresentation<'_> {
    pub(super) fn actions(self) -> ProjectMenuActions {
        ProjectMenuActions {
            project_id: self.project_id,
            active: self.active,
            command_busy: self.command_busy,
            reorder_position: self.reorder_position,
            has_root: self.root.is_some(),
        }
    }
}

pub(super) fn project_actions_button(
    presentation: ProjectMenuPresentation<'_>,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let ProjectMenuPresentation {
        project_id,
        active,
        command_busy,
        open_menu,
        selected,
        row_group,
        reorder_position,
        root,
    } = presentation;
    let actions = ProjectMenuActions {
        project_id,
        active,
        command_busy,
        reorder_position,
        has_root: root.is_some(),
    };
    let menu_is_open = open_menu == Some(project_id);
    let weak_menu_open = shell.clone();
    let weak_menu_action = shell.clone();

    Button::new(format!("project-menu-{project_id:?}"))
        .icon(IconName::Ellipsis)
        .flex_none()
        .accessibility_label("Project actions")
        .tooltip("Project actions")
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .loading(command_busy)
        .disabled(command_busy)
        .selected(menu_is_open)
        .group_hover(row_group.to_owned(), |style| style.opacity(1.))
        .focus(|style| style.opacity(1.))
        .opacity(if menu_is_open || selected { 1. } else { 0. })
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            project_actions_menu(menu, actions, weak_menu_action.clone())
        })
        .on_open_change(move |open, _, cx| {
            let open = *open;
            let _ = weak_menu_open.update(cx, |shell, cx| {
                shell.project_menu = open.then_some(project_id);
                cx.notify();
            });
        })
}

pub(super) fn project_actions_menu(
    menu: PopupMenu,
    actions: ProjectMenuActions,
    weak_menu_action: gpui::WeakEntity<AppShell>,
) -> PopupMenu {
    let ProjectMenuActions {
        project_id,
        active,
        command_busy,
        reorder_position,
        has_root,
    } = actions;

    let weak = weak_menu_action.clone();
    let open_in_finder = PopupMenuItem::new("Open in Finder")
        .disabled(!has_root)
        .on_click(move |_, _, cx| {
            let root = weak.update(cx, |shell, _| {
                shell
                    .project_items
                    .iter()
                    .find(|item| item.id == project_id)
                    .and_then(|item| item.root.clone())
            });
            if let Ok(Some(root)) = root {
                cx.open_with_system(&root);
            }
        });
    let weak = weak_menu_action.clone();
    let rename = PopupMenuItem::new("Rename")
        .disabled(command_busy)
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.rename_project(project_id, window, cx);
            });
        });

    let weak = weak_menu_action.clone();
    let state_action = if active { "Archive" } else { "Restore" };
    let archive = PopupMenuItem::new(state_action)
        .disabled(command_busy)
        .on_click(move |_, _, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.submit_project_command(
                    RuntimeCommand::ArchiveProject {
                        command_id: CommandId::new(),
                        project: project_id,
                        archived: active,
                    },
                    None,
                    cx,
                );
            });
        });

    menu.item(rename)
        .item(open_in_finder)
        .item(reorder_item(
            project_id,
            ProjectMove::Up,
            command_busy,
            reorder_position.can_move_up(),
            weak_menu_action.clone(),
        ))
        .item(reorder_item(
            project_id,
            ProjectMove::Down,
            command_busy,
            reorder_position.can_move_down(),
            weak_menu_action,
        ))
        .item(PopupMenuItem::separator())
        .item(archive)
        .min_w(px(160.))
}

fn reorder_item(
    project_id: ProjectId,
    direction: ProjectMove,
    command_busy: bool,
    can_move: bool,
    weak: gpui::WeakEntity<AppShell>,
) -> PopupMenuItem {
    let label = match direction {
        ProjectMove::Up => "Move up",
        ProjectMove::Down => "Move down",
    };

    PopupMenuItem::new(label)
        .disabled(command_busy || !can_move)
        .on_click(move |_, _, cx| {
            let _ = weak.update(cx, |shell, cx| {
                let Some(before) = reorder_before(&shell.project_items, project_id, direction)
                else {
                    return;
                };
                shell.submit_project_command(
                    RuntimeCommand::ReorderProject {
                        command_id: CommandId::new(),
                        project: project_id,
                        before: match before {
                            ReorderBefore::Project(before_project) => Some(before_project),
                            ReorderBefore::End => None,
                        },
                    },
                    None,
                    cx,
                );
            });
        })
}

#[derive(Clone, Copy)]
enum ProjectMove {
    Up,
    Down,
}

#[derive(Clone, Copy)]
pub(super) enum ProjectPosition {
    Only,
    First,
    Middle,
    Last,
    NotActive,
}

impl ProjectPosition {
    fn can_move_up(self) -> bool {
        matches!(self, Self::Middle | Self::Last)
    }

    fn can_move_down(self) -> bool {
        matches!(self, Self::First | Self::Middle)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ReorderBefore {
    Project(ProjectId),
    End,
}

fn reorder_before(
    projects: &[hull_runtime::ProjectListItem],
    project_id: ProjectId,
    direction: ProjectMove,
) -> Option<ReorderBefore> {
    let active_ids = projects
        .iter()
        .filter(|project| project.archived_at.is_none())
        .map(|project| project.id)
        .collect::<Vec<_>>();
    let position = active_ids.iter().position(|id| *id == project_id)?;

    match direction {
        ProjectMove::Up => Some(ReorderBefore::Project(
            *active_ids.get(position.checked_sub(1)?)?,
        )),
        ProjectMove::Down => {
            if position + 1 >= active_ids.len() {
                return None;
            }
            Some(
                active_ids
                    .get(position + 2)
                    .copied()
                    .map_or(ReorderBefore::End, ReorderBefore::Project),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: ProjectId, order: u64) -> hull_runtime::ProjectListItem {
        hull_runtime::ProjectListItem {
            id,
            name: format!("Project {order}"),
            root: None,
            created_at: None,
            order,
            archived_at: None,
        }
    }

    #[test]
    fn reorder_action_uses_the_stable_target_and_activation_order() {
        let first = ProjectId::new();
        let target = ProjectId::new();
        let third = ProjectId::new();
        let last = ProjectId::new();
        let order_when_opened = vec![
            project(first, 0),
            project(target, 1),
            project(third, 2),
            project(last, 3),
        ];
        let order_when_activated = vec![
            project(third, 0),
            project(first, 1),
            project(target, 2),
            project(last, 3),
        ];

        assert_eq!(
            reorder_before(&order_when_opened, first, ProjectMove::Down),
            Some(ReorderBefore::Project(third))
        );
        assert_eq!(
            reorder_before(&order_when_activated, first, ProjectMove::Down),
            Some(ReorderBefore::Project(last))
        );
        assert_eq!(
            reorder_before(&order_when_activated, third, ProjectMove::Up),
            None
        );
        assert_eq!(
            reorder_before(&order_when_activated, last, ProjectMove::Down),
            None
        );
    }
}
