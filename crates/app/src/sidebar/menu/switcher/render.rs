use gpui::{
    Anchor, Context, DismissEvent, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Icon, IconName, Sizable, ThemeStyled as _, popover::Popover, tooltip::Tooltip,
};

use gpui_kit::TestSupportExt;

use super::{
    Activate, AddState, Choice, CloseSubmenu, Next, Open, Previous, ProjectStatus, SwitcherMenu,
};
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, CONTROL_RADIUS, META_SIZE, SURFACE_RADIUS, spacing,
};

const MENU_WIDTH: f32 = 240.0;
const APPEARANCE_WIDTH: f32 = 160.0;
const ROW_HEIGHT: f32 = 30.0;
const CHECK_WIDTH: f32 = 22.0;

fn navigation(
    panel: gpui::Stateful<gpui::Div>,
    menu: gpui::Entity<SwitcherMenu>,
) -> gpui::Stateful<gpui::Div> {
    let previous = menu.clone();
    let next = menu.clone();
    let open = menu.clone();
    let close = menu.clone();
    panel
        .key_context("ProjectSwitcher")
        .on_action(move |_: &Previous, _, cx| previous.update(cx, |menu, cx| menu.step(false, cx)))
        .on_action(move |_: &Next, _, cx| next.update(cx, |menu, cx| menu.step(true, cx)))
        .on_action(move |_: &Open, window, cx| {
            open.update(cx, |menu, cx| {
                if menu.highlighted == Some(Choice::Appearance) {
                    menu.activate(Choice::Appearance, window, cx);
                }
            })
        })
        .on_action(move |_: &CloseSubmenu, window, cx| {
            close.update(cx, |menu, cx| {
                if menu.appearance_open {
                    menu.close_appearance(window, cx);
                }
            })
        })
        .on_action(move |_: &Activate, window, cx| {
            menu.update(cx, |menu, cx| {
                if let Some(choice) = menu.highlighted {
                    menu.activate(choice, window, cx);
                }
            })
        })
}

impl SwitcherMenu {
    fn row(&self, choice: Choice, label: String, cx: &Context<Self>) -> gpui_kit::base::Button {
        let theme = cx.hull_theme();
        let highlighted = self.highlighted == Some(choice);
        let selected = matches!(choice, Choice::Project(id) if self.data.selected == Some(id));
        let enabled = choice != Choice::Add || self.data.add == AddState::Ready;
        let is_project = matches!(choice, Choice::Project(_));
        let row = gpui_kit::base::Button::new(format!("project-switcher-{choice:?}"))
            .role(if is_project {
                gpui::Role::MenuItemRadio
            } else {
                gpui::Role::MenuItem
            })
            .when(is_project, |row| row.aria_toggled(selected.into()))
            .accessibility_label(match choice {
                Choice::Retry => "Retry loading projects".to_owned(),
                Choice::LoadMore => "Load more projects".to_owned(),
                _ => label.clone(),
            })
            .disabled(!enabled)
            .focusable(false)
            .tab_stop(false)
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(spacing::XS))
            .rounded(px(CONTROL_RADIUS))
            .items_center()
            .text_size(px(BODY_SIZE))
            .text_color(if enabled {
                theme.text
            } else {
                theme.disabled_text
            })
            .when(selected, |row| row.bg(theme.selected))
            .when(highlighted && !selected, |row| row.bg(theme.hover))
            .hover(move |style| {
                style.bg(if selected {
                    theme.selected
                } else {
                    theme.hover
                })
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if !this.appearance_open && this.highlighted != Some(choice) && enabled {
                    this.highlighted = Some(choice);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.activate(choice, window, cx)));
        self.row_content(row, choice, label, cx)
    }

    fn row_content(
        &self,
        row: gpui_kit::base::Button,
        choice: Choice,
        label: String,
        cx: &Context<Self>,
    ) -> gpui_kit::base::Button {
        let theme = cx.hull_theme();
        let selected = matches!(choice, Choice::Project(id) if self.data.selected == Some(id));
        let tooltip = label.clone();
        row.when(matches!(choice, Choice::Project(_)), |row| {
            row.child(
                div()
                    .w(px(CHECK_WIDTH))
                    .flex_shrink_0()
                    .when(selected, |cell| {
                        cell.child(Icon::new(IconName::Check).xsmall())
                    }),
            )
        })
        .child(
            div()
                .id(format!("project-switcher-label-{choice:?}"))
                .min_w_0()
                .flex_1()
                .truncate()
                .child(label)
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
        )
        .when(
            choice == Choice::Add && self.data.add == AddState::Busy,
            |row| {
                row.child(crate::hull_spinner::hull_spinner(
                    crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                    true,
                    cx,
                ))
            },
        )
        .when(choice == Choice::Appearance, |row| {
            row.child(Icon::new(IconName::ChevronRight).xsmall())
        })
        .when(choice == Choice::Quit, |row| {
            row.child(div().text_color(theme.text_muted).child("⌘Q"))
        })
    }

    fn appearance_row(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        let open_weak = weak.clone();
        let focus = self.appearance_focus.clone();
        let trigger = self.row(Choice::Appearance, "Appearance".into(), cx);
        Popover::new("project-switcher-appearance")
            .appearance(false)
            .overlay_closable(false)
            .anchor(Anchor::LeftCenter)
            .track_focus(&focus)
            .open(self.appearance_open)
            .trigger(trigger)
            .content(move |_, _, cx| {
                weak.upgrade()
                    .map(|menu| menu.read(cx).appearance_panel(&menu, cx))
                    .unwrap_or_else(|| div().into_any_element())
            })
            .on_open_change(move |open, window, cx| {
                drop(open_weak.update(cx, |menu, cx| {
                    if *open && !menu.appearance_open {
                        menu.appearance_open = true;
                        menu.highlighted = Some(Choice::System);
                        cx.notify();
                    } else if !*open && menu.appearance_open {
                        menu.close_appearance(window, cx);
                    }
                }));
            })
    }

    fn appearance_panel(&self, menu: &gpui::Entity<Self>, cx: &gpui::App) -> gpui::AnyElement {
        let selected = self.data.appearance;
        let rows = [
            (Choice::System, "System", selected.is_none()),
            (
                Choice::Light,
                "Light",
                matches!(
                    selected,
                    Some(gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight)
                ),
            ),
            (
                Choice::Dark,
                "Dark",
                matches!(
                    selected,
                    Some(gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
                ),
            ),
            (Choice::Contrast, "Increase contrast", self.data.contrast),
        ];
        let bounds = self.appearance_bounds.clone();
        div()
            .id("project-appearance-menu")
            .debug_selector(|| "project-appearance-menu".into())
            .track_focus(&self.appearance_focus)
            .map(|panel| navigation(panel, menu.clone()))
            .w(px(APPEARANCE_WIDTH))
            .p(px(spacing::XXS))
            .flex()
            .flex_col()
            .popover_style(cx)
            .rounded(px(SURFACE_RADIUS))
            .child(
                gpui::canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {})
                    .absolute()
                    .size_full()
                    .top_0()
                    .left_0(),
            )
            .children(rows.into_iter().map(|(choice, label, checked)| {
                self.appearance_option(menu, choice, label, checked, cx)
            }))
            .into_any_element()
    }

    fn appearance_option(
        &self,
        menu: &gpui::Entity<Self>,
        choice: Choice,
        label: &'static str,
        checked: bool,
        cx: &gpui::App,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let menu = menu.clone();
        let row = gpui_kit::base::Button::new(format!("project-appearance-{choice:?}"))
            .role(gpui::Role::MenuItemCheckBox)
            .aria_toggled(checked.into())
            .accessibility_label(label)
            .focusable(false)
            .tab_stop(false)
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(spacing::XS))
            .rounded(px(CONTROL_RADIUS))
            .items_center()
            .justify_start()
            .text_size(px(BODY_SIZE))
            .when(self.highlighted == Some(choice), |row| row.bg(theme.hover))
            .hover(move |style| style.bg(theme.hover))
            .child(div().w(px(CHECK_WIDTH)).when(checked, |cell| {
                cell.child(Icon::new(IconName::Check).xsmall())
            }))
            .child(label)
            .on_click(move |_, window, cx| {
                menu.update(cx, |menu, cx| menu.activate(choice, window, cx))
            });
        div()
            .when(choice == Choice::Contrast, |section| {
                section.border_t_1().border_color(theme.border)
            })
            .child(row)
    }
}

impl SwitcherMenu {
    fn project_status(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let status = div().flex().flex_col();
        match self.data.status {
            ProjectStatus::Loading | ProjectStatus::LoadingMore => {
                status.child(self.loading_status(cx))
            }
            ProjectStatus::Failed(label) => status
                .child(
                    div()
                        .id("project-switcher-error")
                        .role(gpui::Role::Label)
                        .aria_label(label)
                        .px(px(spacing::XS))
                        .h(px(ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child(label)
                        .test_support(),
                )
                .child(self.row(Choice::Retry, "Retry".into(), cx)),
            ProjectStatus::Ready if self.data.has_more => status
                .when(self.data.projects.is_empty(), |status| {
                    status.child(
                        div()
                            .px(px(spacing::XS))
                            .h(px(ROW_HEIGHT))
                            .flex()
                            .items_center()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.text_muted)
                            .child("No active projects on this page"),
                    )
                })
                .child(self.row(Choice::LoadMore, "Load more".into(), cx)),
            ProjectStatus::Ready if self.data.projects.is_empty() => status.child(
                div()
                    .px(px(spacing::XS))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No active projects"),
            ),
            ProjectStatus::Ready => status,
        }
        .into_any_element()
    }

    fn loading_status(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let more = self.data.status == ProjectStatus::LoadingMore;
        div()
            .px(px(spacing::XS))
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .text_size(px(if more { BODY_SIZE } else { META_SIZE }))
            .text_color(if more { theme.text } else { theme.text_muted })
            .child(if more {
                "Loading more…"
            } else {
                "Loading projects…"
            })
            .when(more, |row| {
                row.justify_between()
                    .child(crate::hull_spinner::hull_spinner(
                        crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                        true,
                        cx,
                    ))
            })
            .into_any_element()
    }

    fn menu_header(&self, window: &Window, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        div()
            .id("project-switcher-menu")
            .debug_selector(|| "project-switcher-menu".into())
            .role(gpui::Role::Menu)
            .aria_label("Switch project")
            .track_focus(&self.focus)
            .w(px(MENU_WIDTH))
            .max_h(window.viewport_size().height * 0.8)
            .p(px(spacing::XXS))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .popover_style(cx)
            .rounded(px(SURFACE_RADIUS))
            .map(|panel| navigation(panel, cx.entity()))
            // The submenu is a deferred popup outside this menu's hitbox.
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                let inside_submenu = this.appearance_open
                    && this
                        .appearance_bounds
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position));
                if !inside_submenu {
                    cx.emit(DismissEvent);
                }
            }))
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    this.return_focus.focus(window, cx);
                    cx.emit(DismissEvent);
                }),
            )
            .child(
                div()
                    .px(px(spacing::XS))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Local"),
            )
            .child(div().border_b_1().border_color(theme.border))
            .child(
                div()
                    .px(px(spacing::XS))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_faint)
                    .child("Projects"),
            )
    }
}

impl Render for SwitcherMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut menu = self.menu_header(window, cx);
        for (id, name) in &self.data.projects {
            menu = menu.child(self.row(Choice::Project(*id), name.clone(), cx));
        }
        menu.child(self.project_status(cx))
            .child(div().border_b_1().border_color(theme.border))
            .child(
                self.row(
                    Choice::Add,
                    if self.data.add == AddState::Busy {
                        "Adding project…"
                    } else {
                        "Add project…"
                    }
                    .into(),
                    cx,
                ),
            )
            .child(div().border_b_1().border_color(theme.border))
            .child(self.appearance_row(cx))
            .child(self.row(Choice::About, "About Hull".into(), cx))
            .child(div().border_b_1().border_color(theme.border))
            .child(self.row(Choice::Quit, "Quit Hull".into(), cx))
    }
}
