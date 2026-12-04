use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{META_SIZE, spacing};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, WeakEntity, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement as _,
    tooltip::{ManagedTooltipExt as _, Tooltip},
    v_flex,
};
use hull_runtime::SkillSourceView;
use std::{cell::RefCell, path::Path};

const SKILL_FOLDER_BUTTON_WIDTH: f32 = 160.0;
const ADD_SKILL_FOLDER_WIDTH: f32 = 120.0;

#[derive(Clone)]
struct FolderDialogState {
    sources: Option<Vec<SkillSourceView>>,
    loading: bool,
    error: Option<String>,
    host: Option<RuntimeHostData>,
    project: Option<hull_core::ProjectId>,
    context: Option<tokio_util::sync::CancellationToken>,
    busy: bool,
    weak: WeakEntity<SkillsView>,
    scroll: gpui::ScrollHandle,
    add_focus: (gpui::FocusHandle, Rc<Cell<bool>>),
    retry_focus: (gpui::FocusHandle, Rc<Cell<bool>>),
    source_focus: HashMap<SkillSourceId, (gpui::FocusHandle, Rc<Cell<bool>>)>,
}

pub(super) fn render_folder_dialog(
    context: tokio_util::sync::CancellationToken,
    cx: &mut Context<SkillsView>,
) -> AnyElement {
    let weak = cx.weak_entity();
    action_button(
        "manage-skill-folders",
        ActionVariant::Outline,
        ActionSize::Default,
    )
    .label("Manage skill folders…")
    .w(px(SKILL_FOLDER_BUTTON_WIDTH))
    .on_click(move |_, window, app| {
        if !context.is_cancelled()
            && weak.upgrade().is_some_and(|view| {
                let view = view.read(app);
                view.detail.is_none() && view.discover.is_none()
            })
        {
            open_folder_dialog(window, app, weak.clone(), context.clone());
        }
    })
    .into_any_element()
}

fn open_folder_dialog(
    window: &mut Window,
    app: &mut App,
    weak: WeakEntity<SkillsView>,
    context: tokio_util::sync::CancellationToken,
) {
    let bound = weak
        .upgrade()
        .is_some_and(|entity| entity.read(app).data.is_some());
    let context = Rc::new(RefCell::new(bound.then_some(context)));
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, _, app| {
        let Some(entity) = weak.upgrade() else {
            return dialog;
        };
        let view = entity.read(app);
        if context.borrow().is_none() && view.data.is_some() {
            *context.borrow_mut() = Some(view.library_context.clone());
        }
        let expired = context
            .borrow()
            .as_ref()
            .is_some_and(|token| token.is_cancelled());
        let scroll = view.folder_scroll.clone();
        let retry_was_focused = view.folder_retry_focus.1.clone();
        let dialog = dialog
            .title("Skill folders")
            .width(px(crate::components::DIALOG_WIDTH))
            .footer(
                gpui_component::dialog::DialogFooter::new()
                    .child(crate::components::dialog_close_action("Done", false)),
            )
            .on_close(move |_, _, _| {
                scroll.set_offset(gpui::point(px(0.), px(0.)));
                retry_was_focused.set(false);
            });
        if expired {
            return dialog.child("Reopen skill folders for the current project.");
        }
        let state = FolderDialogState {
            sources: view.snapshot.as_ref().map(|snapshot| {
                snapshot
                    .sources
                    .iter()
                    .filter(|source| source.scope.is_some())
                    .cloned()
                    .collect()
            }),
            loading: view.loading,
            error: view.error.clone(),
            host: view.data.clone(),
            project: view.project,
            context: context.borrow().clone(),
            busy: view.busy,
            weak: weak.clone(),
            scroll: view.folder_scroll.clone(),
            add_focus: view.folder_add_focus.clone(),
            retry_focus: view.folder_retry_focus.clone(),
            source_focus: view.folder_source_focus.clone(),
        };
        dialog.content(move |content, _, cx| folder_dialog_content(content, state.clone(), cx))
    });
}

fn folder_dialog_content(
    content: gpui_component::dialog::DialogContent,
    state: FolderDialogState,
    cx: &mut App,
) -> gpui_component::dialog::DialogContent {
    let theme = cx.hull_theme();
    let header = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(spacing::XXS))
        .child(
            div()
                .debug_selector(|| "skill-folder-description".into())
                .text_size(px(crate::theme::BODY_SIZE))
                .text_color(theme.text_muted)
                .child("Hull discovers skills in these folders."),
        )
        .when(state.sources.is_some(), |header| {
            header.child(
                crate::components::focus_reveal_region(
                    state.scroll.clone(),
                    &state.add_focus.0,
                    &state.add_focus.1,
                )
                .flex_shrink_0()
                .pr(px(spacing::XXS))
                .child(add_folder_button(&state)),
            )
        });
    let mut body = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(spacing::MD))
        .child(header)
        .children(render_folder_status(&state, cx));
    if let Some(sources) = &state.sources {
        let rows = sources.iter().enumerate().map(|(index, source)| {
            render_folder_row(source, index + 1 < sources.len(), &state, cx)
        });
        body = body
            .child(
                crate::components::outlined_surface(div(), theme)
                    .w_full()
                    .debug_selector(|| "skill-folder-list".into())
                    .rounded(px(crate::theme::CONTROL_RADIUS))
                    .overflow_hidden()
                    .children(rows),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Removing a folder stops discovery; its files stay in place."),
            );
    }
    content.min_h_0().overflow_hidden().child(
        div()
            .w_full()
            .flex_1()
            .overflow_y_scrollbar()
            .scrollbar_focus_clearance(px(spacing::XXS))
            .scroll_handle(&state.scroll)
            .child(body),
    )
}

fn render_folder_status(state: &FolderDialogState, cx: &mut App) -> Vec<AnyElement> {
    let mut status = Vec::new();
    if state.loading {
        let loading = crate::components::loading_status(
            "skill-folders-loading",
            "Loading skill folders…",
            cx,
        );
        status.push(loading.into_any_element());
    }
    if state.host.is_some()
        && (!state.loading || state.sources.is_some())
        && let Some(error) = state.error.clone()
    {
        let focus = state.retry_focus.0.clone();
        let was_focused = state.retry_focus.1.clone();
        let retry_focus = focus.clone();
        let action_focus = focus.clone();
        let retry = state.weak.clone();
        let project = state.project;
        let host = state.host.clone();
        let context = state.context.clone();
        let rendered_error = error.clone();
        let activate = Rc::new(move |window: &mut gpui::Window, app: &mut App| {
            retry
                .update(app, |view, cx| {
                    if folder_context_current(view, project, host.as_ref(), context.as_ref())
                        && view.error.as_ref() == Some(&rendered_error)
                        && !view.loading
                    {
                        if retry_focus.contains_focused(window, cx) {
                            window.focus_next(cx);
                        }
                        was_focused.set(false);
                        view.refresh(cx);
                        cx.notify();
                    }
                })
                .ok();
        });
        let click = activate.clone();
        status.push(
            crate::components::focus_reveal_region(
                state.scroll.clone(),
                &focus,
                &state.retry_focus.1,
            )
            .on_action(move |_: &gpui_component::dialog::Confirm, window, app| {
                if action_focus.contains_focused(window, app) {
                    activate(window, app);
                    app.stop_propagation();
                } else {
                    app.propagate();
                }
            })
            .child(crate::components::error_state(
                "retry-skill-folders",
                error,
                state.loading,
                move |_, window, app| click(window, app),
                cx,
            ))
            .into_any_element(),
        );
    } else {
        state.retry_focus.1.set(false);
    }
    if state.host.is_none() && state.sources.is_none() {
        let unavailable = div().child("Connect Hull to manage skill folders.");
        status.push(unavailable.into_any_element());
    }
    status
}

fn folder_context_current(
    view: &SkillsView,
    project: Option<hull_core::ProjectId>,
    host: Option<&RuntimeHostData>,
    context: Option<&tokio_util::sync::CancellationToken>,
) -> bool {
    context.is_some_and(|context| !context.is_cancelled())
        && view.project == project
        && host.is_some_and(|host| view.data.as_ref().is_some_and(|data| data.same_host(host)))
}

fn add_folder_button(state: &FolderDialogState) -> impl IntoElement {
    let weak = state.weak.clone();
    let host = state.host.clone();
    let project = state.project;
    let context = state.context.clone();
    let busy = state.busy;
    let current = move |view: &SkillsView| {
        folder_context_current(view, project, host.as_ref(), context.as_ref()) && !view.busy
    };
    action_button(
        "add-skill-folder",
        ActionVariant::Outline,
        ActionSize::Default,
    )
    .label("Add folder")
    .w(px(ADD_SKILL_FOLDER_WIDTH))
    .dropdown_menu(move |menu, _, _| {
        let project_weak = weak.clone();
        let user_weak = weak.clone();
        let project_current = current.clone();
        let user_current = current.clone();
        menu.item(
            PopupMenuItem::new("Add project folder…")
                .disabled(busy || project.is_none())
                .on_click(move |_, _, app| {
                    if let Some(project) = project {
                        project_weak
                            .update(app, |view, cx| {
                                if project_current(view) {
                                    view.register_folder(SkillSourceScope::Project(project), cx);
                                }
                            })
                            .ok();
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Add user folder…")
                .disabled(busy)
                .on_click(move |_, _, app| {
                    user_weak
                        .update(app, |view, cx| {
                            if user_current(view) {
                                view.register_folder(SkillSourceScope::User, cx);
                            }
                        })
                        .ok();
                }),
        )
    })
}

fn render_folder_row(
    source: &SkillSourceView,
    has_next: bool,
    state: &FolderDialogState,
    cx: &App,
) -> AnyElement {
    let source_id = source.id.clone();
    let remove_source = (*source).clone();
    let remove_weak = state.weak.clone();
    let host = state.host.clone();
    let project = state.project;
    let context = state.context.clone();
    let scope = match source.scope {
        Some(SkillSourceScope::User) => "User",
        Some(SkillSourceScope::Project(_)) => "Project",
        None => "",
    };
    let full_path = source.path.as_deref().map_or_else(String::new, |path| {
        crate::transcript::without_control_and_bidi(&path.to_string_lossy())
    });
    let path = display_folder_path(
        Path::new(&full_path),
        source.scope == Some(SkillSourceScope::User),
    );
    let label = format!("{scope} · {full_path}");
    let remove_label = format!("Remove {scope} skill folder: {full_path}");
    let theme = cx.hull_theme();
    let row = h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .min_h(px(51.))
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .when(has_next, |row| row.border_b_1().border_color(theme.border))
        .child(
            div()
                .id(format!("skill-folder-path-{}", source_id.0))
                .min_w_0()
                .flex_1()
                .role(gpui::Role::Label)
                .aria_label(label.clone())
                .managed_tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .child(format!("{scope} · {path}")),
        )
        .when(!source.can_unregister, |row| {
            row.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Default"),
            )
        })
        .when(source.can_unregister, |row| {
            row.child(
                action_button(
                    format!("remove-skill-source-{}", source_id.0),
                    ActionVariant::Icon,
                    ActionSize::Small,
                )
                .icon(gpui_kit::assets::IconName::CircleMinus)
                .accessibility_label(remove_label.clone())
                .tooltip(remove_label)
                .disabled(state.busy)
                .on_click(move |_, _, app| {
                    let source = remove_source.clone();
                    remove_weak
                        .update(app, |view, cx| {
                            if folder_context_current(
                                view,
                                project,
                                host.as_ref(),
                                context.as_ref(),
                            ) {
                                view.unregister_folder(source, cx);
                            }
                        })
                        .ok();
                }),
            )
        })
        .into_any_element();
    if let Some((focus, was_focused)) = state.source_focus.get(&source.id) {
        crate::components::focus_reveal_region(state.scroll.clone(), focus, was_focused)
            .child(row)
            .into_any_element()
    } else {
        row
    }
}

pub(super) fn display_folder_path(path: &Path, user_scope: bool) -> String {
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
