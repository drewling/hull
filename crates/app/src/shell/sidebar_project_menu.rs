#[allow(clippy::wildcard_imports)]
use super::*;
use gpui_component::Selectable;
use gpui_component::Sizable;
use gpui_component::menu::DropdownMenu;
use gpui_component::spinner::Spinner;

#[derive(Clone, Copy)]
pub(super) struct ProjectMenuPresentation<'a> {
    pub(super) project_id: ProjectId,
    pub(super) active: bool,
    pub(super) command_busy: bool,
    pub(super) open_menu: Option<ProjectId>,
    pub(super) selected: bool,
    pub(super) row_group: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct ProjectMenuActions {
    project_id: ProjectId,
    active: bool,
    command_busy: bool,
}

impl ProjectMenuPresentation<'_> {
    pub(super) fn actions(self) -> ProjectMenuActions {
        ProjectMenuActions {
            project_id: self.project_id,
            active: self.active,
            command_busy: self.command_busy,
        }
    }
}

pub(super) fn project_actions_button(
    presentation: ProjectMenuPresentation<'_>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let ProjectMenuPresentation {
        project_id,
        active,
        command_busy,
        open_menu,
        selected,
        row_group,
    } = presentation;
    let actions = ProjectMenuActions {
        project_id,
        active,
        command_busy,
    };
    let menu_is_open = open_menu == Some(project_id);
    let weak_menu_open = shell.clone();
    let weak_menu_action = shell.clone();

    Button::new(format!("project-menu-{project_id:?}"))
        .flex_none()
        .accessibility_label("Project actions")
        .tooltip("Project actions")
        .small()
        .ghost()
        .rounded(px(CONTROL_RADIUS))
        .child(if command_busy {
            Spinner::new()
                .with_size(gpui::px(crate::theme::HULL_SPINNER_INLINE_SIZE))
                .color(
                    (if theme.increase_contrast {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .into(),
                )
                .into_any_element()
        } else {
            Icon::new(IconName::Ellipsis).into_any_element()
        })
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
    } = actions;

    let weak = weak_menu_action.clone();
    let rename = PopupMenuItem::new("Rename")
        .disabled(command_busy)
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.rename_project(project_id, window, cx);
            });
        });

    let state_action = if active { "Archive" } else { "Restore" };
    let archive = PopupMenuItem::new(state_action)
        .disabled(command_busy)
        .on_click(move |_, _, cx| {
            let _ = weak_menu_action.update(cx, |shell, cx| {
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
        .item(PopupMenuItem::separator())
        .item(archive)
        .min_w(px(160.))
}
