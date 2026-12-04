use crate::theme::ActiveHullTheme as _;
use gpui::{FontWeight, IntoElement, div, prelude::*, px};
use gpui_component::{
    Disableable, ElementExt as _, FocusableExt as _, Sizable, ThemeStyled as _,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
};

/// Shared maximum width for chat-aligned surfaces.
pub(crate) const CHAT_COLUMN_MAX_WIDTH: f32 = 720.0;
/// Shared width for confirm and small-form dialogs.
pub(crate) const DIALOG_WIDTH: f32 = 420.0;
pub(crate) const DIALOG_SECONDARY_ACTION_WIDTH: f32 = 68.0;
/// Shared width for standard dialogs.
pub(crate) const STANDARD_DIALOG_WIDTH: f32 = 504.0;
pub(crate) const FOCUS_REVEAL_INSET: f32 = crate::theme::spacing::XXS;

pub(crate) fn dialog_close_action(
    label: &'static str,
    disabled: bool,
) -> gpui_component::dialog::DialogClose {
    gpui_component::dialog::DialogClose::new().trigger(move |button| {
        style_action_button(
            button.label(label),
            ActionButtonStyle::new(
                ButtonTone::Default,
                ButtonSize::Regular,
                ButtonContent::Label,
            ),
            ButtonSize::Regular,
        )
        .w(px(DIALOG_SECONDARY_ACTION_WIDTH))
        .disabled(disabled)
    })
}

pub(crate) fn welcome_card<T: gpui::Styled + gpui::StatefulInteractiveElement>(
    button: T,
    theme: crate::theme::Theme,
    keyboard_focused: bool,
) -> T {
    let (hover_fill, hover_border) = theme.accent_hover();
    outlined_surface(button, theme)
        .h(px(crate::theme::WELCOME_CARD_HEIGHT))
        .flex_1()
        .justify_start()
        .px(px(crate::theme::WELCOME_CARD_PADDING))
        .bg(theme.bg)
        .text_color(theme.text)
        .text_size(px(crate::theme::BODY_SIZE))
        .hover(move |style| {
            let style = style.bg(hover_fill).border_color(hover_border);
            if keyboard_focused {
                style.shadow(crate::theme::outer_focus_shadow(theme.focus, theme.bg))
            } else if theme.dark {
                style
            } else {
                style.shadow(vec![
                    gpui::BoxShadow::new(px(0.), px(3.), theme.accent.opacity(36. / 255.).into())
                        .blur_radius(px(10.)),
                ])
            }
        })
        .active(move |style| {
            let style = style.bg(theme.selected).border_color(theme.border);
            if keyboard_focused {
                style
            } else {
                style.shadow_none()
            }
        })
        .focus_visible(move |style| {
            style.shadow(crate::theme::outer_focus_shadow(theme.focus, theme.bg))
        })
}

pub(crate) fn outlined_surface<T: gpui::Styled>(surface: T, theme: crate::theme::Theme) -> T {
    surface
        .rounded(px(crate::theme::SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
}

pub(crate) fn raised_surface(theme: crate::theme::Theme) -> gpui::Div {
    outlined_surface(div(), theme).bg(theme.raised)
}

pub(crate) enum RevealScroll {
    Container(gpui::ScrollHandle),
    BelowToast(gpui::ScrollHandle),
    List(gpui::ListState),
}

impl From<gpui::ScrollHandle> for RevealScroll {
    fn from(scroll: gpui::ScrollHandle) -> Self {
        Self::Container(scroll)
    }
}

impl From<gpui::ListState> for RevealScroll {
    fn from(list: gpui::ListState) -> Self {
        Self::List(list)
    }
}

pub(crate) fn focus_reveal_region(
    scroll: impl Into<RevealScroll> + 'static,
    focus: &gpui::FocusHandle,
    was_focused: &std::rc::Rc<std::cell::Cell<bool>>,
) -> gpui::Div {
    div()
        .track_focus(focus)
        .on_prepaint(reveal_focused(scroll, focus.clone(), was_focused.clone()))
}

pub(crate) fn reveal_focused(
    scroll: impl Into<RevealScroll>,
    focus: gpui::FocusHandle,
    was_focused: std::rc::Rc<std::cell::Cell<bool>>,
) -> impl FnOnce(gpui::Bounds<gpui::Pixels>, &mut gpui::Window, &mut gpui::App) {
    let scroll = scroll.into();
    move |bounds, window, cx| {
        let focused = focus.contains_focused(window, cx);
        let viewport = match &scroll {
            RevealScroll::Container(scroll) | RevealScroll::BelowToast(scroll) => scroll.bounds(),
            RevealScroll::List(_) => {
                if !was_focused.replace(focused) && focused {
                    // The list holds its layout borrow while its children prepaint.
                    window.defer(cx, move |window, cx| {
                        if focus.contains_focused(window, cx) {
                            reveal_bounds(scroll, bounds, window, cx);
                        }
                    });
                }
                return;
            }
        };
        let fully_clipped = bounds.bottom() <= viewport.top() || bounds.top() >= viewport.bottom();
        // Nested scroll regions can track the same focus with distinct reveal state.
        let newly_clipped_by_resize = window.with_global_id(
            gpui::ElementId::named_usize(
                "focus-reveal-viewport",
                std::rc::Rc::as_ptr(&was_focused) as usize,
            ),
            |id, window| {
                window.with_element_state(
                    id,
                    |previous: Option<(gpui::Size<gpui::Pixels>, bool)>, _| {
                        let newly_clipped = previous.is_some_and(|(size, was_clipped)| {
                            !was_clipped
                                && fully_clipped
                                && (viewport.size.height < size.height
                                    || viewport.size.width < size.width)
                        });
                        (newly_clipped, (viewport.size, fully_clipped))
                    },
                )
            },
        );
        let was_focused = was_focused.replace(focused);
        if !focused || (was_focused && !newly_clipped_by_resize) {
            return;
        }
        reveal_bounds(scroll, bounds, window, cx);
    }
}

pub(crate) fn popup_fallback_scroll(
    panel: gpui::Stateful<gpui::Div>,
    fallback: &(gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
) -> gpui::Stateful<gpui::Div> {
    panel.when(fallback.1.get(), |panel| {
        panel.overflow_y_scroll().track_scroll(&fallback.0)
    })
}

pub(crate) fn wheel_moved_scroll(
    scroll: &gpui::ScrollHandle,
    fallback: &(gpui::ScrollHandle, std::rc::Rc<std::cell::Cell<bool>>),
    event: &gpui::ScrollWheelEvent,
    window: &gpui::Window,
) -> bool {
    let scroll = if fallback.1.get() {
        &fallback.0
    } else {
        scroll
    };
    let offset = scroll.offset().y;
    let max = scroll.max_offset().y;
    let delta = event.delta.pixel_delta(window.line_height());
    let delta = if delta.y == px(0.) { delta.x } else { delta.y };
    // GPUI applies the wheel delta before clamping on the next layout.
    scroll.bounds().contains(&event.position)
        && offset.clamp(-max, px(0.)) != (offset - delta).clamp(-max, px(0.))
}

pub(crate) fn reveal_keyboard_highlight(
    scroll: gpui::ScrollHandle,
    active: std::rc::Rc<std::cell::Cell<bool>>,
    highlighted: bool,
    pending: std::rc::Rc<std::cell::Cell<bool>>,
) -> impl FnOnce(gpui::Bounds<gpui::Pixels>, &mut gpui::Window, &mut gpui::App) {
    move |bounds, window, cx| {
        if active.get() && highlighted && window.last_input_was_keyboard() && pending.replace(false)
        {
            reveal_bounds(scroll.into(), bounds, window, cx);
        }
    }
}

fn reveal_bounds(
    scroll: RevealScroll,
    mut bounds: gpui::Bounds<gpui::Pixels>,
    window: &gpui::Window,
    cx: &mut gpui::App,
) {
    use crate::toast_stack::ToastWindowExt as _;
    let below_toast = matches!(&scroll, RevealScroll::BelowToast(_));
    let viewport = match &scroll {
        RevealScroll::Container(scroll) | RevealScroll::BelowToast(scroll) => {
            let viewport = scroll.bounds();
            if below_toast
                && let Some(shelf) = window.toast_shelf_bounds(cx)
                && shelf.left() < bounds.right()
                && shelf.right() > bounds.left()
                && shelf.top() > viewport.top()
                && shelf.bottom() < viewport.bottom()
            {
                let clearance = (shelf.bottom() - viewport.top() + px(crate::theme::spacing::SM))
                    .max(px(FOCUS_REVEAL_INSET))
                    - px(FOCUS_REVEAL_INSET);
                bounds.origin.y -= clearance;
                bounds.size.height += clearance;
            }
            if gpui_kit::base::reveal_scroll_bounds(scroll, bounds, px(FOCUS_REVEAL_INSET), false) {
                cx.refresh_windows();
            }
            return;
        }
        RevealScroll::List(list) => list.viewport_bounds(),
    };
    let inset = px(FOCUS_REVEAL_INSET);
    let delta = if bounds.top() < viewport.top() + inset {
        viewport.top() + inset - bounds.top()
    } else if bounds.bottom() > viewport.bottom() - inset {
        viewport.bottom() - inset - bounds.bottom()
    } else {
        px(0.)
    };
    if delta != px(0.) {
        if let RevealScroll::List(list) = scroll {
            list.scroll_by(-delta);
        }
        cx.refresh_windows();
    }
}

mod copy_button;
mod list_state;
mod toggle;
pub(crate) use toggle::{checkbox, toggle};

pub(crate) use copy_button::copy_button;
pub(crate) use list_state::{
    empty_state, empty_state_note, error_message, error_row, error_state, error_state_with_button,
    loading_state, loading_status,
};

pub(crate) fn text_input_state(
    input: Input,
    disabled: bool,
    invalid: bool,
    cx: &gpui::App,
) -> Input {
    let theme = cx.hull_theme();
    gpui::Styled::h(input, px(crate::theme::CONTROL_HEIGHT))
        .disabled(disabled)
        .when(disabled, |input| {
            input.bg(theme.disabled_surface.opacity(0.6))
        })
        .when(invalid && !disabled, |input| {
            input
                .border_color(theme.status_error)
                .focus_border_color(theme.status_error.into())
        })
}

pub(crate) fn search_input(input: Input, cx: &gpui::App) -> Input {
    input.prefix(
        gpui_component::Icon::new(gpui_component::IconName::Search)
            .size(px(crate::theme::INLINE_ICON_SIZE))
            .text_color(cx.hull_theme().text_muted),
    )
}

pub(crate) fn settings_search_input(input: Input, cx: &gpui::App) -> Input {
    gpui::Styled::h(search_input(input, cx), px(crate::theme::CONTROL_HEIGHT))
}

pub(crate) fn select_trigger(button: Button, disabled: bool, cx: &gpui::App) -> Button {
    let theme = cx.hull_theme();
    style_action_button(
        button.dropdown_caret(true),
        ActionButtonStyle::new(
            ButtonTone::Default,
            ButtonSize::Regular,
            ButtonContent::IconLabel,
        ),
        ButtonSize::Regular,
    )
    .focus_ring(false)
    .when(!disabled, |button| {
        button
            .bg(theme.bg)
            .pointer_border(
                theme.border_strong,
                theme.text_muted,
                (theme.bg, theme.bg),
                gpui_component::button::PointerBorderPlacement::Inside,
            )
            .focus_visible(move |style| {
                style.shadow(crate::theme::outer_focus_shadow(theme.focus, theme.bg))
            })
    })
}

#[derive(Clone, Copy)]
pub(crate) enum ButtonTone {
    Default,
    Primary,
    Destructive,
}

#[derive(Clone, Copy)]
pub(crate) enum ButtonSize {
    Compact,
    Regular,
}

#[derive(Clone, Copy)]
pub(crate) enum ButtonContent {
    Label,
    IconLabel,
    IconOnly,
}

#[derive(Clone, Copy)]
pub(crate) struct ActionButtonStyle {
    tone: ButtonTone,
    size: ButtonSize,
    content: ButtonContent,
}

impl ActionButtonStyle {
    pub(crate) const fn new(tone: ButtonTone, size: ButtonSize, content: ButtonContent) -> Self {
        Self {
            tone,
            size,
            content,
        }
    }

    pub(crate) const fn icon(tone: ButtonTone, size: ButtonSize) -> Self {
        Self::new(tone, size, ButtonContent::IconOnly)
    }
}

// Compatibility aliases for App-owned callers until their migration lands.
#[expect(
    non_upper_case_globals,
    reason = "temporary ActionVariant compatibility"
)]
impl ActionButtonStyle {
    pub(crate) const Primary: Self = Self::new(
        ButtonTone::Primary,
        ButtonSize::Regular,
        ButtonContent::Label,
    );
    pub(crate) const Secondary: Self = Self::new(
        ButtonTone::Default,
        ButtonSize::Regular,
        ButtonContent::Label,
    );
    pub(crate) const Outline: Self = Self::new(
        ButtonTone::Default,
        ButtonSize::Regular,
        ButtonContent::Label,
    );
    pub(crate) const Destructive: Self = Self::new(
        ButtonTone::Destructive,
        ButtonSize::Regular,
        ButtonContent::Label,
    );
    pub(crate) const Ghost: Self = Self::new(
        ButtonTone::Default,
        ButtonSize::Regular,
        ButtonContent::Label,
    );
    pub(crate) const Icon: Self = Self::new(
        ButtonTone::Default,
        ButtonSize::Regular,
        ButtonContent::IconOnly,
    );
    pub(crate) const IconSquare: Self = Self::Icon;
}

pub(crate) type ActionVariant = ActionButtonStyle;

#[expect(non_upper_case_globals, reason = "temporary ActionSize compatibility")]
impl ButtonSize {
    pub(crate) const Small: Self = Self::Compact;
    pub(crate) const Default: Self = Self::Regular;
}

pub(crate) type ActionSize = ButtonSize;

pub(crate) fn apply_button_tone(button: Button, tone: ButtonTone) -> Button {
    match tone {
        ButtonTone::Default => button.outline(),
        ButtonTone::Primary => button.primary(),
        ButtonTone::Destructive => button.danger(),
    }
}

pub(crate) fn apply_action_variant(button: Button, style: ActionVariant) -> Button {
    apply_button_tone(button, style.tone).glass()
}

pub(crate) fn action_button_with_style(
    id: impl Into<gpui::ElementId>,
    style: ActionButtonStyle,
) -> Button {
    style_action_button(Button::new(id), style, style.size)
}

pub(crate) fn action_button(
    id: impl Into<gpui::ElementId>,
    style: ActionButtonStyle,
    size: ButtonSize,
) -> Button {
    style_action_button(Button::new(id), style, size)
}

pub(crate) fn style_action_button(
    button: Button,
    style: ActionButtonStyle,
    size: ButtonSize,
) -> Button {
    let height = match size {
        ButtonSize::Compact => crate::theme::CONTROL_HEIGHT_SM,
        ButtonSize::Regular => crate::theme::CONTROL_HEIGHT,
    };
    let button = match size {
        ButtonSize::Compact => button.small(),
        ButtonSize::Regular => button.with_size(gpui_component::Size::Medium),
    };
    let button = apply_action_variant(button, style);
    if matches!(style.content, ButtonContent::IconOnly) {
        button.size(px(height)).rounded_full()
    } else {
        let button = button.h(px(height)).rounded(px(height / 2.));
        if matches!(style.tone, ButtonTone::Default) && matches!(size, ButtonSize::Compact) {
            button.min_w(px(72.)).px(px(crate::theme::spacing::XS))
        } else {
            button.px(px(crate::theme::spacing::SM))
        }
    }
}

pub(crate) fn inset_focus_control(
    child: impl IntoElement,
    focus: &gpui::FocusHandle,
    window: &gpui::Window,
    cx: &gpui::App,
    (radius, show_focus): (f32, bool),
) -> impl IntoElement + gpui::Styled {
    let ring = crate::theme::focus_ring(child, focus, window, cx)
        .border_0()
        .relative()
        .rounded(px(radius))
        .when(
            show_focus && focus.is_focused(window) && window.last_input_was_keyboard(),
            |ring| {
                ring.child(crate::theme::focus_outline(
                    radius,
                    0.,
                    cx.hull_theme().focus,
                ))
            },
        );
    #[cfg(feature = "offscreen-capture")]
    let ring = {
        use gpui_kit::TestSupportExt as _;
        ring.id(gpui::ElementId::from(focus))
            .test_support()
            .track_focus(&focus.clone().tab_stop(true))
    };
    ring
}

pub(crate) fn composer_menu_row(keyboard_highlight: bool, cx: &gpui::App) -> gpui::Div {
    div()
        .h(px(crate::theme::CONTROL_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .menu_row_style(cx)
        .text_size(px(crate::theme::BODY_SIZE))
        .text_color(cx.hull_theme().text)
        .when(keyboard_highlight, |row| composer_menu_row_focus(row, cx))
}

pub(crate) fn composer_menu_row_focus<T: gpui::Styled>(row: T, cx: &gpui::App) -> T {
    row.shadow(vec![crate::theme::inset_focus_shadow(
        cx,
        px(crate::theme::spacing::XXXS),
    )])
}

pub(crate) fn composer_menu_shell(id: &'static str, cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .min_h_0()
        .menu_content_style(cx)
        .flex()
        .flex_col()
        .menu_surface_style(cx)
}

pub(crate) fn page_title(text: impl IntoElement) -> gpui::Div {
    div()
        .on_prepaint(gpui_kit::base::Root::observe_actionable_bounds)
        .text_size(px(crate::theme::PAGE_TITLE_SIZE))
        .line_height(px(crate::theme::PAGE_TITLE_LINE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

pub(crate) fn settings_section(
    title: impl IntoElement,
    subtitle: impl IntoElement,
    trailing: Option<gpui::AnyElement>,
    children: impl IntoElement,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::spacing::LG))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::spacing::XS))
                .on_prepaint(|bounds, window, cx| {
                    gpui_kit::base::Root::observe_content_obstruction(bounds, false, window, cx);
                })
                .child(
                    h_flex()
                        .on_prepaint(gpui_kit::base::Root::observe_actionable_bounds)
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(crate::theme::spacing::XS))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(crate::theme::PAGE_TITLE_SIZE))
                                .line_height(px(crate::theme::PAGE_TITLE_LINE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(title),
                        )
                        .when_some(trailing, gpui::ParentElement::child),
                )
                .child(
                    div()
                        .text_size(px(crate::theme::BODY_SIZE))
                        .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                        .text_color(theme.text_muted)
                        .child(subtitle),
                ),
        )
        .child(children)
}

pub(crate) fn section_heading(
    label: impl IntoElement,
    trailing: Option<gpui::AnyElement>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let label = div()
        .flex_1()
        .min_w_0()
        .text_size(px(16.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(label);
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .child(label)
        .when_some(trailing, gpui::ParentElement::child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn button_activates_from_its_supplied_focus_handle(cx: &mut gpui::TestAppContext) {
        use gpui::{KeyUpEvent, Keystroke};
        use std::{cell::Cell, rc::Rc};

        struct Host {
            focus: gpui::FocusHandle,
            clicks: Rc<Cell<usize>>,
        }
        impl gpui::Render for Host {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let clicks = self.clicks.clone();
                div().tab_group().child(
                    action_button_with_style(
                        "supplied-focus",
                        ActionButtonStyle::new(
                            ButtonTone::Primary,
                            ButtonSize::Regular,
                            ButtonContent::Label,
                        ),
                    )
                    .track_focus(&self.focus)
                    .label("Connect")
                    .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                )
            }
        }
        cx.update(crate::theme::init_test_app);
        let clicks = Rc::new(Cell::new(0));
        let (host, window) = cx.add_window_view({
            let clicks = clicks.clone();
            move |_, cx| Host {
                focus: cx.focus_handle(),
                clicks,
            }
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            assert!(
                host.read(cx).focus.is_focused(window),
                "Tab focuses the supplied handle"
            );
        });
        for (index, key) in ["enter", "space"].into_iter().enumerate() {
            window.simulate_keystrokes(key);
            window.simulate_event(KeyUpEvent {
                keystroke: Keystroke::parse(key).unwrap(),
            });
            assert_eq!(clicks.get(), index + 1, "{key} activates exactly once");
        }
    }

    #[gpui::test]
    fn explicit_button_justification_moves_content_without_changing_default(
        cx: &mut gpui::TestAppContext,
    ) {
        struct AlignmentHarness;
        impl gpui::Render for AlignmentHarness {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div()
                    .flex()
                    .flex_col()
                    .child(
                        action_button_with_style(
                            "leading",
                            ActionButtonStyle::new(
                                ButtonTone::Default,
                                ButtonSize::Regular,
                                ButtonContent::Label,
                            ),
                        )
                        .w(px(180.))
                        .justify_start()
                        .child(
                            div()
                                .debug_selector(|| "leading-label".into())
                                .child("Choice"),
                        ),
                    )
                    .child(
                        action_button_with_style(
                            "centered",
                            ActionButtonStyle::new(
                                ButtonTone::Default,
                                ButtonSize::Regular,
                                ButtonContent::Label,
                            ),
                        )
                        .w(px(180.))
                        .child(
                            div()
                                .debug_selector(|| "centered-label".into())
                                .child("Choice"),
                        ),
                    )
            }
        }

        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|_, _| AlignmentHarness);
        window.update(|window, cx| window.draw(cx).clear(cx));
        let leading = window.debug_bounds("leading-label").unwrap();
        let centered = window.debug_bounds("centered-label").unwrap();
        assert!(leading.left() + px(40.) < centered.left());
    }

    #[gpui::test]
    fn small_outline_edit_keeps_height_and_keyboard_action(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use std::{cell::Cell, rc::Rc};
        struct Host(Rc<Cell<bool>>);
        impl gpui::Render for Host {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let clicked = self.0.clone();
                div().font_family("Inter").flex().items_start().child(
                    action_button_with_style(
                        "small-outline-edit",
                        ActionButtonStyle::new(
                            ButtonTone::Default,
                            ButtonSize::Compact,
                            ButtonContent::Label,
                        ),
                    )
                    .label("Edit")
                    .on_click(move |_, _, _| clicked.set(true)),
                )
            }
        }
        cx.update(crate::theme::init_test_app);
        let clicked = Rc::new(Cell::new(false));
        let state = clicked.clone();
        let (_, window) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| Host(state));
            gpui_kit::base::Root::new(host, window, cx)
        });
        window.update(|window, cx| {
            window.activate_window();
            window.draw(cx).clear(cx);
        });
        let bounds = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.label() == Some("Edit"))
                .expect("action is accessible")
                .bounds()
        });
        assert_eq!(bounds.size.height, px(24.));
        window.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Edit") && item.focused() == Some(true))
            );
        });
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        window.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(gpui::KeyUpEvent { keystroke });
        assert!(clicked.get(), "keyboard activation remains available");
    }

    #[gpui::test]
    fn shared_dialog_aligns_title_and_body_at_standard_inset(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, size};
        use gpui_component::WindowExt as _;
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui::EmptyView);
            gpui_component::Root::new(content, window, cx)
        });
        window.simulate_resize(size(px(760.), px(480.)));
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog
                    .title(div().debug_selector(|| "inset-title".into()).child("Title"))
                    .child(div().debug_selector(|| "inset-body".into()).child("Body"))
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let dialog = window.debug_bounds("dialog-0").unwrap();
        let title = window.debug_bounds("inset-title").unwrap();
        let body = window.debug_bounds("inset-body").unwrap();
        assert_eq!(title.left() - dialog.left(), px(25.));
        assert_eq!(title.top() - dialog.top(), px(29.));
        assert_eq!(body.top() - title.bottom(), px(12.));
        assert_eq!(body.left(), title.left());
        let close = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.visible() && item.label() == Some("Close"))
                .expect("dialog close")
                .bounds()
        });
        assert_eq!(close.size, size(px(28.), px(28.)));
        assert_eq!(dialog.right() - close.right(), px(25.));
        assert_eq!(close.top() - dialog.top(), px(25.));
        assert!(title.right() + px(8.) <= close.left());
    }

    #[gpui::test]
    fn shared_dialog_places_header_above_title_and_aligns_close(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, size};
        use gpui_component::WindowExt as _;
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui::EmptyView);
            gpui_component::Root::new(content, window, cx)
        });
        window.simulate_resize(size(px(760.), px(480.)));
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog
                    .header(div().h(px(24.)).debug_selector(|| "dialog-header".into()))
                    .title(
                        div()
                            .debug_selector(|| "header-title".into())
                            .child("Title"),
                    )
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let dialog = window.debug_bounds("dialog-0").unwrap();
        let header = window.debug_bounds("dialog-header").unwrap();
        let title = window.debug_bounds("header-title").unwrap();
        let close = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.visible() && item.label() == Some("Close"))
                .expect("dialog close")
                .bounds()
        });
        assert_eq!(header.top() - dialog.top(), px(21.));
        assert_eq!(close.top(), header.top());
        assert_eq!(title.top() - header.bottom(), px(22.));
        assert!(title.right() + px(8.) <= close.left());
    }

    #[gpui::test]
    fn dialog_without_close_keeps_title_natural_and_body_spaced(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, size};
        use gpui_component::WindowExt as _;
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui::EmptyView);
            gpui_component::Root::new(content, window, cx)
        });
        window.simulate_resize(size(px(760.), px(480.)));
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog
                    .close_button(false)
                    .title(
                        div()
                            .debug_selector(|| "natural-title".into())
                            .child("Title"),
                    )
                    .child(div().debug_selector(|| "natural-body".into()).child("Body"))
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let title = window.debug_bounds("natural-title").unwrap();
        let body = window.debug_bounds("natural-body").unwrap();
        assert_eq!(title.size.height, px(20.));
        assert_eq!(body.top() - title.bottom(), px(8.));
        window.update(|window, _| {
            assert!(
                !gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.visible() && item.label() == Some("Close"))
            );
        });
    }

    #[gpui::test]
    fn dialog_without_close_allows_long_title_to_wrap(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, size};
        use gpui_component::WindowExt as _;
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui::EmptyView);
            gpui_component::Root::new(content, window, cx)
        });
        window.simulate_resize(size(px(360.), px(480.)));
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog
                    .width(px(320.))
                    .close_button(false)
                    .title(div().debug_selector(|| "natural-long-title".into()).child(
                        "A long dialog title that must wrap naturally when the close button is absent",
                    ))
                    .child(div().debug_selector(|| "natural-long-body".into()).child("Body"))
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let title = window.debug_bounds("natural-long-title").unwrap();
        let body = window.debug_bounds("natural-long-body").unwrap();
        assert!(title.size.height > px(20.));
        assert_eq!(body.top() - title.bottom(), px(8.));
    }

    #[gpui::test]
    fn compact_dialog_keeps_close_clear_of_a_wrapped_title_with_custom_padding(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{AppContext as _, size};
        use gpui_component::WindowExt as _;
        cx.update(crate::theme::init_test_app);
        let (_, window) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui::EmptyView);
            gpui_component::Root::new(content, window, cx)
        });
        window.simulate_resize(size(px(360.), px(480.)));
        window.update(|window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog.width(px(320.)).p(px(32.)).title(
                    div()
                        .debug_selector(|| "wrapped-title".into())
                        .child("A long dialog title that wraps without covering the close button"),
                )
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let dialog = window.debug_bounds("dialog-0").unwrap();
        let title = window.debug_bounds("wrapped-title").unwrap();
        let close = window.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .find(|item| item.visible() && item.label() == Some("Close"))
                .expect("dialog close")
                .bounds()
        });
        assert_eq!(close.size, size(px(28.), px(28.)));
        assert_eq!(dialog.right() - close.right(), px(33.));
        assert_eq!(close.top() - dialog.top(), px(33.));
        assert!(title.right() + px(8.) <= close.left());
    }

    #[gpui::test]
    fn tab_reveals_last_control_in_a_tall_shared_dialog(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, size};
        use gpui_component::WindowExt as _;
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(true);
        });
        let (_, window) = cx.add_window_view(|window, cx| {
            let content = cx.new(|_| gpui::EmptyView);
            gpui_component::Root::new(content, window, cx)
        });
        window.simulate_resize(size(px(760.), px(480.)));
        let (first, last) = window.update(|_, cx| {
            (
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            )
        });
        let target = last.clone();
        window.update(|window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                dialog
                    .title("Long form")
                    .close_button(false)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("first")
                                    .h(px(32.))
                                    .track_focus(&first)
                                    .debug_selector(|| "first-control".into()),
                            )
                            .child(div().h(px(650.)))
                            .child(
                                div()
                                    .id("last")
                                    .h(px(32.))
                                    .track_focus(&target)
                                    .debug_selector(|| "last-control".into()),
                            ),
                    )
                    .footer(div().h(px(32.)).debug_selector(|| "footer-probe".into()))
            });
            window.draw(cx).clear(cx);
        });
        window.run_until_parked();
        window.simulate_keystrokes("tab tab");
        let focused_last = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            last.is_focused(window)
        });
        assert!(focused_last, "Tab must focus the last control");
        let control = window.debug_bounds("last-control").unwrap();
        let footer = window.debug_bounds("footer-probe").unwrap();
        assert!(
            control.bottom() <= footer.top(),
            "focused control {control:?} is below footer {footer:?}"
        );
        window.simulate_event(gpui::ScrollWheelEvent {
            position: gpui::point(px(300.), px(250.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(500.))),
            ..Default::default()
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let after_wheel = window.debug_bounds("last-control").unwrap();
        assert!(
            after_wheel.top() > control.top(),
            "manual scrolling must not snap back"
        );
        assert_eq!(window.debug_bounds("footer-probe").unwrap(), footer);
        window.simulate_keystrokes("shift-tab");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let first = window.debug_bounds("first-control").unwrap();
        let dialog = window.debug_bounds("dialog-0").unwrap();
        assert!(
            first.top() >= dialog.top(),
            "first focused control must be revealed: {first:?}"
        );
        assert_eq!(window.debug_bounds("footer-probe").unwrap(), footer);
    }

    #[gpui::test]
    fn retiring_a_lower_dialog_keeps_top_focus_and_restores_original_focus(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        use gpui_component::WindowExt as _;
        struct Host(gpui::FocusHandle);
        impl gpui::Render for Host {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div().id("host").size_full().track_focus(&self.0)
            }
        }
        cx.update(crate::theme::init_test_app);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = slot.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let host = cx.new(|cx| Host(cx.focus_handle()));
            *capture.borrow_mut() = Some(host.clone());
            gpui_component::Root::new(host, window, cx)
        });
        let host = slot.borrow().clone().unwrap();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            host.read(cx).0.clone().focus(window, cx);
        });
        let (lower, upper) = window.update(|window, cx| {
            let lower = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Lower"));
            window.draw(cx).clear(cx);
            let upper = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Upper"));
            window.draw(cx).clear(cx);
            (lower, upper)
        });
        window.update(|window, cx| {
            assert!(upper.is_focused(window));
            window.close_owned_dialog(&lower, cx);
            assert!(
                upper.is_focused(window),
                "removing a lower dialog must not steal focus"
            );
            window.close_owned_dialog(&upper, cx);
            assert!(
                host.read(cx).0.is_focused(window),
                "closing the survivor restores original focus"
            );
        });
    }

    #[gpui::test]
    fn retiring_a_dialog_preserves_newer_focus_outside_it(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use gpui_component::WindowExt as _;
        struct Host(gpui::FocusHandle, gpui::FocusHandle);
        impl gpui::Render for Host {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div()
                    .size_full()
                    .child(div().id("original").track_focus(&self.0))
                    .child(div().id("newer").track_focus(&self.1))
            }
        }
        cx.update(crate::theme::init_test_app);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = slot.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let host = cx.new(|cx| Host(cx.focus_handle(), cx.focus_handle()));
            *capture.borrow_mut() = Some(host.clone());
            gpui_component::Root::new(host, window, cx)
        });
        let host = slot.borrow().clone().unwrap();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let original = host.read(cx).0.clone();
            let newer = host.read(cx).1.clone();
            original.focus(window, cx);
            let owner = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Owned"));
            window.draw(cx).clear(cx);
            newer.focus(window, cx);
            window.close_owned_dialog(&owner, cx);
            assert!(
                newer.is_focused(window),
                "closing the old dialog must not steal newer focus"
            );
        });
    }

    #[gpui::test]
    fn retiring_a_dialog_preserves_deferred_focus_restoration(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use gpui_component::WindowExt as _;
        struct Host(gpui::FocusHandle, gpui::FocusHandle);
        impl gpui::Render for Host {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div()
                    .id("host")
                    .size_full()
                    .track_focus(&self.0)
                    .child(div().id("newer").track_focus(&self.1))
            }
        }
        cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_reduce_motion(false);
        });
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let capture = slot.clone();
        let (_, window) = cx.add_window_view(move |window, cx| {
            let host = cx.new(|cx| Host(cx.focus_handle(), cx.focus_handle()));
            *capture.borrow_mut() = Some(host.clone());
            gpui_component::Root::new(host, window, cx)
        });
        let host = slot.borrow().clone().unwrap();
        let lower = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            host.read(cx).0.clone().focus(window, cx);
            let lower = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Lower"));
            window.draw(cx).clear(cx);
            window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Upper"));
            window.draw(cx).clear(cx);
            lower
        });
        window.simulate_keystrokes("enter");
        let replacement = window.update(|window, cx| {
            window.close_owned_dialog(&lower, cx);
            let replacement =
                window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Replacement"));
            window.draw(cx).clear(cx);
            replacement
        });
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        window.run_until_parked();
        window.update(|window, cx| {
            assert!(
                replacement.is_focused(window),
                "old deferred restore must not steal replacement focus"
            );
            window.close_owned_dialog(&replacement, cx);
            assert!(
                host.read(cx).0.is_focused(window),
                "replacement restores the original focus"
            );
        });
        let lower = window.update(|window, cx| {
            let lower = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Lower"));
            window.draw(cx).clear(cx);
            window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Upper"));
            window.draw(cx).clear(cx);
            lower
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| window.close_owned_dialog(&lower, cx));
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        window.run_until_parked();
        window.update(|window, cx| {
            assert!(
                host.read(cx).0.is_focused(window),
                "retiring the pending target restores original focus without a replacement"
            );
        });
        let lower = window.update(|window, cx| {
            let lower = window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Lower"));
            window.draw(cx).clear(cx);
            window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Upper"));
            window.draw(cx).clear(cx);
            lower
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            host.read(cx).1.clone().focus(window, cx);
            window.close_owned_dialog(&lower, cx);
            let replacement =
                window.open_owned_dialog(cx, |dialog, _, _| dialog.title("Replacement"));
            window.draw(cx).clear(cx);
            window.close_owned_dialog(&replacement, cx);
            assert!(
                host.read(cx).1.is_focused(window),
                "replacement must restore newer external focus"
            );
        });
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        window.run_until_parked();
        window.update(|window, cx| assert!(host.read(cx).1.is_focused(window)));
    }

    #[gpui::test]
    fn shrinking_viewport_reveals_focused_control_without_overriding_wheel(
        cx: &mut gpui::TestAppContext,
    ) {
        struct Root {
            scroll: gpui::ScrollHandle,
            focus: gpui::FocusHandle,
            was_focused: std::rc::Rc<std::cell::Cell<bool>>,
            height: f32,
            width: f32,
        }
        impl gpui::Render for Root {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                div()
                    .id("resize-reveal-viewport")
                    .debug_selector(|| "resize-reveal-viewport".into())
                    .w(px(self.width))
                    .h(px(self.height))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div().h(px(240.)).child(
                            div()
                                .id("resize-reveal-target")
                                .debug_selector(|| "resize-reveal-target".into())
                                .mt(px(130.))
                                .size(px(20.))
                                .track_focus(&self.focus)
                                .on_prepaint(crate::components::reveal_focused(
                                    self.scroll.clone(),
                                    self.focus.clone(),
                                    self.was_focused.clone(),
                                )),
                        ),
                    )
            }
        }
        cx.update(crate::theme::init_test_app);
        let (root, window) = cx.add_window_view(|_, cx| Root {
            scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            was_focused: Default::default(),
            height: 160.,
            width: 120.,
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let focus = root.read(cx).focus.clone();
            focus.focus(window, cx);
            window.draw(cx).clear(cx);
            root.update(cx, |root, cx| {
                root.height = 80.;
                cx.notify();
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let target = window.debug_bounds("resize-reveal-target").unwrap();
        let viewport = window.debug_bounds("resize-reveal-viewport").unwrap();
        assert!(
            target.bottom() <= viewport.bottom(),
            "focused target {target:?} should be revealed inside {viewport:?}"
        );
        window.simulate_event(gpui::ScrollWheelEvent {
            position: gpui::point(px(10.), px(10.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(500.))),
            touch_phase: gpui::TouchPhase::Moved,
            modifiers: gpui::Modifiers::default(),
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                root.read(cx).scroll.offset().y,
                px(0.),
                "wheel scroll must not snap back"
            );
            assert!(root.read(cx).focus.is_focused(window));
            root.update(cx, |root, cx| {
                root.width = 100.;
                cx.notify();
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                root.read(cx).scroll.offset().y,
                px(0.),
                "resize must not undo intentional clipping"
            );
        });
    }

    #[gpui::test]
    fn narrowing_viewport_reveals_control_moved_by_wrapping(cx: &mut gpui::TestAppContext) {
        struct Root {
            scroll: gpui::ScrollHandle,
            focus: gpui::FocusHandle,
            was_focused: std::rc::Rc<std::cell::Cell<bool>>,
            narrow: bool,
        }
        impl gpui::Render for Root {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                div()
                    .id("reflow-viewport")
                    .debug_selector(|| "reflow-viewport".into())
                    .w(px(if self.narrow { 80. } else { 240. }))
                    .h(px(if self.narrow { 90. } else { 80. }))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .child(div().w(px(80.)).h(px(50.)))
                            .child(div().w(px(80.)).h(px(50.)))
                            .child(
                                div()
                                    .id("reflow-target")
                                    .debug_selector(|| "reflow-target".into())
                                    .w(px(80.))
                                    .h(px(50.))
                                    .track_focus(&self.focus)
                                    .on_prepaint(crate::components::reveal_focused(
                                        self.scroll.clone(),
                                        self.focus.clone(),
                                        self.was_focused.clone(),
                                    )),
                            ),
                    )
            }
        }
        cx.update(crate::theme::init_test_app);
        let (root, window) = cx.add_window_view(|_, cx| Root {
            scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            was_focused: Default::default(),
            narrow: false,
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let focus = root.read(cx).focus.clone();
            focus.focus(window, cx);
            window.draw(cx).clear(cx);
            root.update(cx, |root, cx| {
                root.narrow = true;
                cx.notify();
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        let target = window.debug_bounds("reflow-target").unwrap();
        let viewport = window.debug_bounds("reflow-viewport").unwrap();
        assert!(
            target.bottom() <= viewport.bottom(),
            "focused target {target:?} should be revealed inside {viewport:?}"
        );
    }

    #[gpui::test]
    fn vertical_focus_reveal_never_moves_the_horizontal_offset(cx: &mut gpui::TestAppContext) {
        use gpui_component::ElementExt as _;
        struct Root {
            scroll: gpui::ScrollHandle,
            focus: gpui::FocusHandle,
            was_focused: std::rc::Rc<std::cell::Cell<bool>>,
        }
        impl gpui::Render for Root {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                div()
                    .id("vertical-reveal-viewport")
                    .w(px(120.))
                    .h(px(80.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div().w(px(300.)).h(px(220.)).child(
                            div()
                                .id("vertical-reveal-target")
                                .ml(px(200.))
                                .mt(px(170.))
                                .size(px(20.))
                                .track_focus(&self.focus)
                                .on_prepaint(crate::components::reveal_focused(
                                    self.scroll.clone(),
                                    self.focus.clone(),
                                    self.was_focused.clone(),
                                )),
                        ),
                    )
            }
        }
        cx.update(crate::theme::init_test_app);
        let (root, window) = cx.add_window_view(|_, cx| Root {
            scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            was_focused: Default::default(),
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let focus = root.read(cx).focus.clone();
            focus.focus(window, cx);
            window.draw(cx).clear(cx);
        });
        window.update(|_, cx| {
            let scroll = &root.read(cx).scroll;
            assert!(
                scroll.max_offset().x > px(0.),
                "fixture has horizontally overflowing content"
            );
            assert_eq!(
                scroll.offset().x,
                px(0.),
                "vertical reveal must not shift the horizontal offset"
            );
            assert!(
                scroll.offset().y < px(0.),
                "focused target is revealed vertically"
            );
        });
    }
}
