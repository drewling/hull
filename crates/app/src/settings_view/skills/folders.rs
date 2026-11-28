use super::*;
use crate::theme::ActiveHullTheme as _;
use crate::theme::{META_SIZE, spacing};
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Styled,
    WeakEntity, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, ElementExt as _, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement as _,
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
    scroll: gpui::ScrollHandle,
    add_focus: (gpui::FocusHandle, Rc<Cell<bool>>),
    source_focus: HashMap<SkillSourceId, (gpui::FocusHandle, Rc<Cell<bool>>)>,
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
        scroll: view.folder_scroll.clone(),
        add_focus: view.folder_add_focus.clone(),
        source_focus: view.folder_source_focus.clone(),
    };
    let keyboard_state = state.clone();
    let trigger = crate::components::pill_button(
        Button::new("manage-skill-folders")
            .label("Manage skill folders…")
            .outline()
            .small(),
    )
    .w(px(SKILL_FOLDER_BUTTON_WIDTH))
    .on_click(move |event, window, app| {
        if matches!(event, gpui::ClickEvent::Keyboard(_))
            && !gpui_component::WindowExt::has_active_dialog(window, app)
        {
            open_folder_dialog(window, app, keyboard_state.clone());
        }
    });
    gpui_kit::base::DialogTrigger::new(trigger)
        .on_open(move |window, app| open_folder_dialog(window, app, state.clone()))
        .into_any_element()
}

fn open_folder_dialog(window: &mut Window, app: &mut App, state: FolderDialogState) {
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, _, _| {
        let state = state.clone();
        let scroll = state.scroll.clone();
        dialog
            .title("Skill folders")
            .width(px(crate::components::DIALOG_WIDTH))
            .content(move |content, _, cx| folder_dialog_content(content, state.clone(), cx))
            .footer(
                gpui_component::dialog::DialogFooter::new().child(
                    gpui_component::dialog::DialogClose::new()
                        .trigger(|button| crate::components::pill_button(button.label("Done"))),
                ),
            )
            .on_close(move |_, _, _| scroll.set_offset(gpui::point(px(0.), px(0.))))
    });
}

fn folder_dialog_content(
    content: gpui_component::dialog::DialogContent,
    state: FolderDialogState,
    cx: &mut App,
) -> gpui_component::dialog::DialogContent {
    let add = add_folder_button(state.weak.clone(), state.project, state.busy);
    let rows = state
        .sources
        .iter()
        .map(|source| render_folder_row(source, &state, cx));
    let theme = cx.hull_theme();
    content.min_h_0().overflow_hidden().child(
        div()
            .w_full()
            .flex_1()
            .overflow_y_scrollbar()
            .scrollbar_trailing_clearance(px(spacing::XXS))
            .scroll_handle(&state.scroll)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Hull discovers skills in these folders."),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .track_focus(&state.add_focus.0)
                            .on_prepaint(crate::components::reveal_focused(
                                state.scroll.clone(),
                                state.add_focus.0.clone(),
                                state.add_focus.1.clone(),
                            ))
                            .child(add),
                    )
                    .children(rows)
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Removing a folder stops discovery; its files stay in place."),
                    ),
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

fn render_folder_row(source: &SkillSourceView, state: &FolderDialogState, cx: &App) -> AnyElement {
    let source_id = source.id.clone();
    let remove_source = (*source).clone();
    let remove_weak = state.weak.clone();
    let scope = match source.scope {
        Some(SkillSourceScope::User) => "User",
        Some(SkillSourceScope::Project(_)) => "Project",
        None => "",
    };
    let path = source.path.as_deref().map_or_else(String::new, |path| {
        display_folder_path(path, source.scope == Some(SkillSourceScope::User))
    });
    let theme = cx.hull_theme();
    let row = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(div().min_w_0().flex_1().child(format!("{scope} · {path}")))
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
                    .disabled(state.busy)
                    .on_click(move |_, _, app| {
                        let source = remove_source.clone();
                        remove_weak
                            .update(app, |view, cx| view.unregister_folder(source, cx))
                            .ok();
                    }),
            )
        })
        .into_any_element();
    if let Some((focus, was_focused)) = state.source_focus.get(&source.id) {
        div()
            .track_focus(focus)
            .on_prepaint(crate::components::reveal_focused(
                state.scroll.clone(),
                focus.clone(),
                was_focused.clone(),
            ))
            .child(row)
            .into_any_element()
    } else {
        row
    }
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
