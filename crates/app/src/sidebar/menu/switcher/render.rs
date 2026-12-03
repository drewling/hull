use gpui::{
    Context, DismissEvent, InteractiveElement, IntoElement, ParentElement, Render, Styled, Window,
    div, prelude::*, px,
};
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::{
    ElementExt as _, Icon, IconName, Sizable, ThemeStyled as _, tooltip::Tooltip,
};

use gpui_kit::TestSupportExt;

use super::{Activate, AddState, Choice, Next, Previous, ProjectStatus, ROW_HEIGHT, SwitcherMenu};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};

const CHECK_WIDTH: f32 = 22.0;

fn navigation(
    panel: gpui::Stateful<gpui::Div>,
    menu: gpui::Entity<SwitcherMenu>,
) -> gpui::Stateful<gpui::Div> {
    let previous = menu.clone();
    let next = menu.clone();
    panel
        .key_context("ProjectSwitcher")
        .on_action(move |_: &Previous, _, cx| previous.update(cx, |menu, cx| menu.step(false, cx)))
        .on_action(move |_: &Next, _, cx| next.update(cx, |menu, cx| menu.step(true, cx)))
        .on_action(move |_: &Activate, window, cx| {
            menu.update(cx, |menu, cx| {
                if let Some(choice) = menu.highlighted {
                    menu.activate(choice, true, window, cx);
                }
            })
        })
}

impl SwitcherMenu {
    fn row(&self, choice: Choice, label: String, cx: &Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let highlighted = self.highlighted == Some(choice);
        let selected = matches!(choice, Choice::Project(id) if self.data.selected == Some(id));
        let enabled = choice != Choice::Add || self.data.add == AddState::Ready;
        let is_project = matches!(choice, Choice::Project(_));
        let host = matches!(
            choice,
            Choice::Project(_) | Choice::Retry(_) | Choice::LoadMore(_)
        )
        .then(|| self.data.host.clone())
        .flatten();
        let hover_host = host.clone();
        let row = gpui_kit::base::Button::new(format!("project-switcher-{choice:?}"))
            .role(if is_project {
                gpui::Role::MenuItemRadio
            } else {
                gpui::Role::MenuItem
            })
            .when(is_project, |row| row.aria_toggled(selected.into()))
            .accessibility_label(match choice {
                Choice::Retry(_) => "Retry loading projects".to_owned(),
                Choice::LoadMore(_) => "Load more projects".to_owned(),
                _ => label.clone(),
            })
            .disabled(!enabled)
            .focusable(false)
            .tab_stop(false)
            .w_full()
            .when(matches!(choice, Choice::Retry(_)), |row| {
                row.min_h(px(ROW_HEIGHT))
            })
            .when(!matches!(choice, Choice::Retry(_)), |row| {
                row.h(px(ROW_HEIGHT))
            })
            .menu_row_style(cx)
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
                if this.highlighted != Some(choice)
                    && enabled
                    && this.current_row(choice, hover_host.as_ref(), cx)
                {
                    this.pending_page = None;
                    this.highlighted = Some(choice);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.current_row(choice, host.as_ref(), cx) {
                    return;
                }
                this.activate(choice, false, window, cx);
            }));
        let (scroll, active) = self.fallback_scroll.clone();
        let pending = self.fallback_reveal_pending.clone();
        div()
            .id(format!("project-switcher-reveal-{choice:?}"))
            .on_prepaint(crate::components::reveal_keyboard_highlight(
                scroll,
                active,
                highlighted,
                pending,
            ))
            .child(self.row_content(row, choice, label, cx))
            .into_any_element()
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
        if let (Choice::Retry(_), ProjectStatus::Failed(message)) = (choice, self.data.status) {
            return row
                .child(
                    div()
                        .id("project-switcher-error")
                        .role(gpui::Role::Label)
                        .aria_label(message)
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .text_color(theme.text_muted)
                        .child(message)
                        .test_support(),
                )
                .child(div().flex_shrink_0().child(label));
        }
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
                .managed_tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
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
        .when(choice == Choice::Quit, |row| {
            row.child(div().text_color(theme.text_muted).child("⌘Q"))
        })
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
            ProjectStatus::Failed(label) if self.data.failed_offset.is_none() => status.child(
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
            ),
            ProjectStatus::Failed(_) => status.children(
                self.data
                    .failed_offset
                    .map(|offset| self.row(Choice::Retry(offset), "Retry".into(), cx)),
            ),
            ProjectStatus::Ready if self.data.next_offset.is_some() => {
                let offset = self.data.next_offset;
                let rendered_host = self.data.host.clone();
                let scroll = if self.fallback_scroll.1.get() {
                    self.fallback_scroll.0.clone()
                } else {
                    self.scroll.clone()
                };
                let menu = cx.weak_entity();
                status.child(
                    div()
                        .h(px(spacing::XS))
                        .on_prepaint(move |bounds, window, cx| {
                            let viewport = scroll.bounds();
                            if viewport.size.height <= px(0.)
                                || bounds.top() > viewport.bottom() + px(spacing::LG)
                            {
                                return;
                            }
                            let Some(offset) = offset else { return };
                            let keyboard = window.last_input_was_keyboard();
                            let menu = menu.clone();
                            let rendered_host = rendered_host.clone();
                            cx.defer(move |cx| {
                                // The menu, host or cursor may have changed since prepaint.
                                menu.update(cx, |menu, cx| {
                                    if menu.data.status != ProjectStatus::Ready
                                        || menu.data.next_offset != Some(offset)
                                        || !menu.host_matches(rendered_host.as_ref(), cx)
                                    {
                                        return;
                                    }
                                    let count = menu.data.projects.len();
                                    let started = menu
                                        .sidebar
                                        .update(cx, |sidebar, cx| {
                                            if sidebar.error
                                                || sidebar.next_offset != Some(offset)
                                                || sidebar.loading
                                                || sidebar.refreshing
                                                || sidebar.loading_offset.is_some()
                                            {
                                                return false;
                                            }
                                            sidebar.load_more(cx);
                                            sidebar.loading_offset == Some(offset)
                                        })
                                        .unwrap_or(false);
                                    if started {
                                        menu.pending_page = Some((count, keyboard, offset));
                                    }
                                })
                                .ok();
                            });
                        }),
                )
            }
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
        let label = if more {
            "Loading more…"
        } else {
            "Loading projects…"
        };
        div()
            .id("project-switcher-loading")
            .role(gpui::Role::Status)
            .aria_label(label)
            .test_support()
            .px(px(spacing::XS))
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .text_size(px(if more { BODY_SIZE } else { META_SIZE }))
            .text_color(if more { theme.text } else { theme.text_muted })
            .child(label)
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

    fn menu_header(&self, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        crate::components::composer_menu_shell("project-switcher-menu", cx)
            .debug_selector(|| "project-switcher-menu".into())
            .role(gpui::Role::Menu)
            .aria_label("Switch project")
            .track_focus(&self.focus)
            .w(px(crate::sidebar::SWITCHER_WIDTH))
            .max_w_full()
            .map(|panel| crate::components::popup_fallback_scroll(panel, &self.fallback_scroll))
            .map(|panel| navigation(panel, cx.entity()))
            .on_scroll_wheel(
                cx.listener(|this, event: &gpui::ScrollWheelEvent, window, _| {
                    if crate::components::wheel_moved_scroll(
                        &this.scroll,
                        &this.fallback_scroll,
                        event,
                        window,
                    ) {
                        this.pending_page = None;
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    this.return_focus.focus(window, cx);
                    cx.emit(DismissEvent);
                }),
            )
    }
}

impl Render for SwitcherMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let fallback = self.fallback_scroll.1.get();
        if fallback && !self.was_fallback {
            self.fallback_reveal_pending.set(true);
        }
        self.was_fallback = fallback;
        let mut list = div()
            .id("project-switcher-list")
            .min_h_0()
            .when(!self.fallback_scroll.1.get(), |list| {
                list.overflow_y_scroll().track_scroll(&self.scroll)
            })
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
            );
        for (id, name) in &self.data.projects {
            list = list.child(self.row(Choice::Project(*id), name.clone(), cx));
        }
        self.menu_header(cx)
            .child(list.child(self.project_status(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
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
                    .child(self.row(Choice::About, "About Hull".into(), cx))
                    .child(div().border_b_1().border_color(theme.border))
                    .child(self.row(Choice::Quit, "Quit Hull".into(), cx)),
            )
    }
}
