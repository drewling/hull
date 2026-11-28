use super::*;
use crate::theme::ActiveHullTheme as _;
use crate::theme::{META_SIZE, spacing};
use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, Styled, WeakEntity, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
};
use hull_runtime::SkillSourceView;
use std::path::Path;

const SKILL_FOLDER_BUTTON_WIDTH: f32 = 160.0;

#[derive(Clone)]
struct FolderDialogState {
    sources: Vec<SkillSourceView>,
    project: Option<hull_core::ProjectId>,
    busy: bool,
    weak: WeakEntity<SkillsView>,
}

pub(super) fn render_folder_dialog(view: &SkillsView, cx: &mut Context<SkillsView>) -> AnyElement {
    let sources = view.snapshot.as_ref().map_or_else(Vec::new, |snapshot| {
        snapshot
            .sources
            .iter()
            .filter(|source| source.scope.is_some())
            .cloned()
            .collect()
    });
    let state = FolderDialogState {
        sources,
        project: view.project,
        busy: view.busy,
        weak: cx.weak_entity(),
    };
    gpui_component::dialog::Dialog::new(cx)
        .trigger(
            crate::components::pill_button(
                Button::new("manage-skill-folders")
                    .label("Manage skill folders…")
                    .outline()
                    .small(),
            )
            .w(px(SKILL_FOLDER_BUTTON_WIDTH)),
        )
        .title("Skill folders")
        .width(px(crate::components::DIALOG_WIDTH))
        .content(move |content, _, cx| folder_dialog_content(content, state.clone(), cx))
        .into_any_element()
}

fn folder_dialog_content(
    content: gpui_component::dialog::DialogContent,
    state: FolderDialogState,
    cx: &mut App,
) -> gpui_component::dialog::DialogContent {
    let FolderDialogState {
        sources,
        project,
        busy,
        weak,
    } = state;
    let add = add_folder_button(weak.clone(), project, busy);
    let rows = sources
        .iter()
        .map(|source| render_folder_row(source, weak.clone(), busy, cx));
    let theme = cx.hull_theme();
    content
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child("Hull discovers skills in these folders."),
                )
                .child(h_flex().w_full().justify_end().child(add))
                .children(rows)
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Removing a folder stops discovery; its files stay in place."),
                ),
        )
        .child(
            gpui_component::dialog::DialogFooter::new().child(
                gpui_component::dialog::DialogClose::new()
                    .trigger(|button| crate::components::pill_button(button.label("Done"))),
            ),
        )
}

fn add_folder_button(
    weak: WeakEntity<SkillsView>,
    project: Option<hull_core::ProjectId>,
    busy: bool,
) -> impl IntoElement {
    Button::new("add-skill-folder")
        .label("Add folder")
        .small()
        .outline()
        .map(crate::components::pill_button)
        .dropdown_menu(move |menu, _, _| {
            let project_weak = weak.clone();
            let user_weak = weak.clone();
            menu.item(
                PopupMenuItem::new("Add project folder")
                    .disabled(busy || project.is_none())
                    .on_click(move |_, _, app| {
                        if let Some(project) = project {
                            project_weak
                                .update(app, |view, cx| {
                                    view.register_folder(SkillSourceScope::Project(project), cx)
                                })
                                .ok();
                        }
                    }),
            )
            .item(
                PopupMenuItem::new("Add user folder")
                    .disabled(busy)
                    .on_click(move |_, _, app| {
                        user_weak
                            .update(app, |view, cx| {
                                view.register_folder(SkillSourceScope::User, cx)
                            })
                            .ok();
                    }),
            )
        })
}

fn render_folder_row(
    source: &SkillSourceView,
    weak: WeakEntity<SkillsView>,
    busy: bool,
    cx: &App,
) -> AnyElement {
    let source_id = source.id.clone();
    let remove_source = (*source).clone();
    let remove_weak = weak;
    let scope = match source.scope {
        Some(SkillSourceScope::User) => "User",
        Some(SkillSourceScope::Project(_)) => "Project",
        None => "",
    };
    let path = source.path.as_deref().map_or_else(String::new, |path| {
        display_folder_path(path, source.scope == Some(SkillSourceScope::User))
    });
    let theme = cx.hull_theme();
    h_flex()
        .w_full()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_1().child(format!("{scope} · {path}")))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(if source.can_unregister {
                    "Custom"
                } else {
                    "Default"
                }),
        )
        .when(source.can_unregister, |row| {
            row.child(
                Button::new(format!("remove-skill-source-{}", source_id.0))
                    .icon(gpui_kit::assets::IconName::CircleMinus)
                    .small()
                    .ghost()
                    .rounded_full()
                    .accessibility_label(format!("Remove {scope} skill folder"))
                    .tooltip(format!("Remove {scope} skill folder"))
                    .disabled(busy)
                    .on_click(move |_, _, app| {
                        let source = remove_source.clone();
                        remove_weak
                            .update(app, |view, cx| view.unregister_folder(source, cx))
                            .ok();
                    }),
            )
        })
        .into_any_element()
}

fn display_folder_path(path: &Path, user_scope: bool) -> String {
    let components = path
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .filter(|component| *component != "/")
        .collect::<Vec<_>>();
    let tail = components
        .iter()
        .rev()
        .take(2)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    if user_scope {
        format!("~/{tail}")
    } else {
        tail
    }
}
