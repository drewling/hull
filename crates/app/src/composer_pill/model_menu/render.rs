use crate::theme::{ActiveHullTheme as _, CONTROL_HEIGHT, LABEL_SIZE, META_SIZE, spacing};
use gpui::{Context, DismissEvent, Render, Window, div, prelude::*, px};
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::{
    ElementExt as _, Icon, Sizable, ThemeStyled as _, button::Button, input::Input,
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt;

use super::rows::{self, choice_accessible_label, provider_mark};
use super::{
    MODEL_DIVIDER_HEIGHT, MODEL_HEADING_HEIGHT, MODEL_HEADING_INSET, MODEL_ICON_SIZE,
    MODEL_MENU_MAX_WIDTH, MODEL_ROW_GAP, MODEL_TAG_PADDING, ModelMenu, ModelMenuNotice, is_model,
    is_removed, model_warning,
};

impl Render for ModelMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_index = self.choices.len();
        let search_label = if let Some(choice) = self.choices.get(self.selected) {
            format!(
                "Search models. Highlighted: {}",
                choice_accessible_label(choice, self.route_suffix(self.selected).as_deref())
            )
        } else if self.show_settings && self.selected == settings_index {
            "Search models. Highlighted: Manage providers…".to_owned()
        } else {
            "Search models. No model highlighted".to_owned()
        };
        let keyboard = window.last_input_was_keyboard();
        let no_provider = self.no_provider_state();
        let no_search = self.no_search_state();
        let fallback = self.fallback_scroll.1.get();
        if fallback && !self.was_fallback {
            self.fallback_reveal_pending.set(true);
        }
        self.was_fallback = fallback;
        let mut pending_heading = None;
        let rows: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(index, choice)| {
                if choice.heading.is_some() {
                    pending_heading = choice.heading.clone();
                }
                self.visible(choice, cx)
                    .then(|| (index, pending_heading.take()))
            })
            .collect();
        let no_models = !no_search
            && !self.search.read(cx).value().is_empty()
            && !rows
                .iter()
                .any(|(index, _)| self.choices.get(*index).is_some_and(is_model));
        crate::components::composer_menu_shell("model-menu", cx)
            .when(fallback, |menu| {
                menu.overflow_y_scroll()
                    .track_scroll(&self.fallback_scroll.0)
            })
            .when(no_search, |menu| {
                menu.track_focus(&self.menu_focus).focusable()
            })
            .role(gpui::Role::Menu)
            .aria_label("Choose model")
            .w(px(MODEL_MENU_MAX_WIDTH))
            .max_w_full()
            .min_w_0()
            .on_scroll_wheel(
                cx.listener(|this, event: &gpui::ScrollWheelEvent, window, _| {
                    if !this.initial_reveal_pending {
                        return;
                    }
                    let scroll = if this.fallback_scroll.1.get() {
                        &this.fallback_scroll.0
                    } else {
                        &this.scroll
                    };
                    let offset = scroll.offset().y;
                    let max = scroll.max_offset().y;
                    let delta = event.delta.pixel_delta(window.line_height());
                    let delta = if delta.y == px(0.) { delta.x } else { delta.y };
                    // GPUI applies the wheel delta before clamping on the next layout.
                    if scroll.bounds().contains(&event.position)
                        && offset.clamp(-max, px(0.)) != (offset - delta).clamp(-max, px(0.))
                    {
                        this.initial_reveal_pending = false;
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &gpui_kit::base::actions::Cancel, window, cx| {
                    if let Some(focus) = &this.return_focus {
                        focus.focus(window, cx);
                    }
                    cx.emit(DismissEvent);
                    cx.stop_propagation();
                }),
            )
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if event.keystroke.key == "tab"
                    && !modifiers.alt
                    && !modifiers.control
                    && !modifiers.platform
                    && !modifiers.function
                {
                    cx.emit(DismissEvent);
                    return;
                }
                if modifiers != gpui::Modifiers::default() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.step(false, cx),
                    "down" => this.step(true, cx),
                    "enter" => this.activate(this.selected, window, cx),
                    "space" if this.no_search_state() => this.activate(this.selected, window, cx),
                    "escape" => {
                        if let Some(focus) = &this.return_focus {
                            focus.focus(window, cx);
                        }
                        cx.emit(DismissEvent);
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .when(!no_search, |menu| {
                menu.child(
                    div()
                        .h(px(CONTROL_HEIGHT + MODEL_ROW_GAP + MODEL_DIVIDER_HEIGHT))
                        .flex_shrink_0()
                        .pb(px(MODEL_ROW_GAP))
                        .border_b_1()
                        .border_color(cx.hull_theme().border)
                        .child(
                            crate::components::search_input(Input::new(&self.search), cx)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .small()
                                .gap(px(spacing::ICON_GAP))
                                .text_size(px(crate::theme::BODY_SIZE))
                                .aria_label(search_label)
                                .w_full(),
                        ),
                )
            })
            .child(
                div()
                    .id("model-menu-results")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .when(fallback, |list| list.flex_none())
                    .when(!fallback, |list| {
                        list.overflow_y_scroll().track_scroll(&self.scroll)
                    })
                    .when(no_provider, |menu| {
                        menu.child(rows::not_connected_status(cx))
                    })
                    .when_some(self.status.clone(), |menu, status| match status {
                        ModelMenuNotice::SelectionUnavailableWithRoutes => menu,
                        ModelMenuNotice::Checking | ModelMenuNotice::Refreshing => {
                            let label = if status == ModelMenuNotice::Checking {
                                "Checking providers…"
                            } else {
                                "Refreshing saved models…"
                            };
                            menu.child(
                                div()
                                    .id("model-refresh-status")
                                    .role(gpui::Role::Status)
                                    .flex()
                                    .items_center()
                                    .gap(px(spacing::ICON_GAP))
                                    .px(px(spacing::SM))
                                    .py(px(spacing::XS))
                                    .text_size(px(META_SIZE))
                                    .text_color(cx.hull_theme().text_muted)
                                    .child(crate::hull_spinner::hull_spinner(
                                        MODEL_ICON_SIZE,
                                        true,
                                        cx,
                                    ))
                                    .child(label),
                            )
                        }
                        ModelMenuNotice::Text(status) => menu.child(
                            div()
                                .id("model-session-status")
                                .flex()
                                .items_center()
                                .gap(px(spacing::XS))
                                .aria_label(status.clone())
                                .min_w_0()
                                .whitespace_normal()
                                .px(px(spacing::SM))
                                .py(px(spacing::XS))
                                .text_size(px(META_SIZE))
                                .text_color(cx.hull_theme().text_muted)
                                .child(div().min_w_0().whitespace_normal().child(status.clone()))
                                .managed_tooltip(move |window, cx| {
                                    Tooltip::new(status.clone()).build(window, cx)
                                }),
                        ),
                        ModelMenuNotice::SelectionUnavailableNoRoutes => menu.child(
                            rows::unavailable_status("Model selection unavailable", None, cx),
                        ),
                        ModelMenuNotice::ModelDetailsUnavailable => menu.child(
                            rows::unavailable_status("Model details unavailable", None, cx),
                        ),
                        ModelMenuNotice::PendingModelFailed(message) => {
                            menu.child(super::model_warning::discovery_warning(
                                message.as_deref().unwrap_or(
                                    "Couldn’t apply the pending model. Current selection shown.",
                                ),
                                cx,
                            ))
                        }
                    })
                    .when(no_models, |menu| {
                        // Say what was searched for and offer the one way out, as the approved frame does.
                        let message = format!("No models match “{}”", self.search.read(cx).value());
                        menu.child(
                            div()
                                .id("model-no-matches")
                                .role(gpui::Role::Status)
                                .aria_label(message.clone())
                                .flex()
                                .flex_col()
                                .gap(px(MODEL_ROW_GAP))
                                .text_size(px(crate::theme::BODY_SIZE))
                                .text_color(cx.hull_theme().text)
                                .child(
                                    div()
                                        .h(px(CONTROL_HEIGHT))
                                        .px(px(spacing::XS))
                                        .flex()
                                        .items_center()
                                        .child(div().min_w_0().truncate().child(message)),
                                )
                                .child(
                                    crate::components::apply_action_variant(
                                        Button::new("model-search-clear")
                                            .accessibility_label("Clear search")
                                            .w_full()
                                            .h(px(CONTROL_HEIGHT))
                                            .menu_row_style(cx),
                                        crate::components::ActionVariant::Ghost,
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .text_size(px(crate::theme::BODY_SIZE))
                                            .child("Clear search"),
                                    )
                                    .text_color(cx.hull_theme().accent)
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.search.update(cx, |search, cx| {
                                                search.set_value("", window, cx);
                                            });
                                        },
                                    )),
                                )
                                .test_support(),
                        )
                    })
                    .children(rows.into_iter().filter_map(|(index, heading)| {
                        self.choices.get(index).map(|choice| {
                            let (scroll, active) = self.fallback_scroll.clone();
                            let pending = self.fallback_reveal_pending.clone();
                            let highlighted = self.selected == index;
                            div()
                                .flex()
                                .flex_col()
                                .flex_shrink_0()
                                .when_some(heading, |row, heading| {
                                    row.child(
                                        div()
                                            .h(px(MODEL_HEADING_HEIGHT))
                                            .flex()
                                            .items_end()
                                            .gap(px(MODEL_TAG_PADDING))
                                            .pb(px(spacing::XXS))
                                            .pl(px(MODEL_HEADING_INSET))
                                            .child(
                                                div()
                                                    .size(px(MODEL_ICON_SIZE))
                                                    .flex_shrink_0()
                                                    .children(
                                                        provider_mark(&heading, cx.hull_theme())
                                                            .map(|(path, color)| {
                                                                gpui::svg()
                                                                    .path(path)
                                                                    .size(px(MODEL_ICON_SIZE))
                                                                    .text_color(color)
                                                            }),
                                                    ),
                                            )
                                            .text_size(px(LABEL_SIZE))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(cx.hull_theme().text_faint)
                                            .child(heading),
                                    )
                                })
                                .pb(px(MODEL_ROW_GAP))
                                .child(
                                    div()
                                        .id(("model-reveal", index))
                                        .on_prepaint(crate::components::reveal_keyboard_highlight(
                                            scroll,
                                            active,
                                            highlighted,
                                            pending,
                                        ))
                                        .child(if is_removed(choice) {
                                            model_warning::removed_notice(choice, cx)
                                                .into_any_element()
                                        } else {
                                            self.item(index, choice, cx)
                                                .child(self.row(index, choice, keyboard, cx))
                                                .into_any_element()
                                        }),
                                )
                        })
                    })),
            )
            .when(self.show_settings, |menu| {
                let (scroll, active) = self.fallback_scroll.clone();
                let pending = self.fallback_reveal_pending.clone();
                let highlighted = self.selected == settings_index;
                menu.child(
                    div()
                        .id("model-menu-divider")
                        .flex_shrink_0()
                        .h(px(MODEL_DIVIDER_HEIGHT))
                        .w_full()
                        .mb(px(MODEL_ROW_GAP))
                        .bg(cx.hull_theme().border),
                )
                .child(
                    div()
                        .id("model-settings")
                        .on_prepaint(crate::components::reveal_keyboard_highlight(
                            scroll,
                            active,
                            highlighted,
                            pending,
                        ))
                        .role(gpui::Role::MenuItem)
                        .aria_label("Manage providers…")
                        .flex_shrink_0()
                        .h(px(CONTROL_HEIGHT))
                        .flex()
                        .items_center()
                        .gap(px(spacing::ICON_GAP))
                        .menu_row_style(cx)
                        .text_size(px(crate::theme::BODY_SIZE))
                        .when(self.selected == settings_index && keyboard, |row| {
                            crate::components::composer_menu_row_focus(
                                row.bg(cx.hull_theme().hover),
                                cx,
                            )
                        })
                        .hover(|row| row.bg(cx.hull_theme().hover))
                        .cursor_pointer()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::Settings2)
                                .size(px(crate::theme::ICON_SIZE))
                                .text_color(cx.hull_theme().text_muted),
                        )
                        .child("Manage providers…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate(settings_index, window, cx);
                        }))
                        .test_support(),
                )
            })
    }
}
