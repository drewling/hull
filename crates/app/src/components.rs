use crate::theme::ActiveHullTheme as _;
use gpui::{FontWeight, IntoElement, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _, Colorize, ElementExt as _, FocusableExt as _, Sizable, ThemeStyled as _,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    h_flex,
    input::Input,
};

/// Shared maximum width for chat-aligned surfaces.
pub(crate) const CHAT_COLUMN_MAX_WIDTH: f32 = 720.0;
/// Shared width for confirm and small-form dialogs.
pub(crate) const DIALOG_WIDTH: f32 = 420.0;
/// Shared width for standard dialogs.
pub(crate) const STANDARD_DIALOG_WIDTH: f32 = 504.0;
pub(crate) const FOCUS_REVEAL_INSET: f32 = crate::theme::spacing::XXS;

pub(crate) fn raised_surface(theme: crate::theme::Theme) -> gpui::Div {
    div()
        .rounded(px(crate::theme::SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
}

pub(crate) enum RevealScroll {
    Container(gpui::ScrollHandle),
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
        if was_focused.replace(focused) || !focused {
            return;
        }
        let reveal = move |scroll: RevealScroll, cx: &mut gpui::App| {
            let viewport = match &scroll {
                RevealScroll::Container(scroll) => scroll.bounds(),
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
                match scroll {
                    RevealScroll::Container(scroll) => {
                        let mut offset = scroll.offset();
                        let next = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
                        if next == offset.y {
                            return;
                        }
                        offset.y = next;
                        scroll.set_offset(offset);
                    }
                    RevealScroll::List(list) => list.scroll_by(-delta),
                }
                cx.refresh_windows();
            }
        };
        if matches!(&scroll, RevealScroll::List(_)) {
            // The list holds its layout borrow while its children prepaint.
            window.defer(cx, move |window, cx| {
                if focus.contains_focused(window, cx) {
                    reveal(scroll, cx);
                }
            });
        } else {
            reveal(scroll, cx);
        }
    }
}

mod copy_button;
mod list_state;
mod toggle;
pub(crate) use toggle::{checkbox, toggle};

pub(crate) use copy_button::copy_button;
pub(crate) use list_state::{
    empty_state, empty_state_note, error_message, error_row, error_state, error_state_with_button,
    loading_state,
};

pub(crate) fn text_input_state(
    input: Input,
    disabled: bool,
    invalid: bool,
    cx: &gpui::App,
) -> Input {
    let theme = cx.hull_theme();
    input
        .disabled(disabled)
        .when(disabled, |input| {
            input.bg(theme.disabled_surface.opacity(0.6))
        })
        .when(invalid && !disabled, |input| {
            input.border_color(theme.status_error)
        })
}

pub(crate) fn search_input(input: Input, cx: &gpui::App) -> Input {
    input.prefix(
        gpui_component::Icon::new(gpui_component::IconName::Search)
            .size(px(crate::theme::INLINE_ICON_SIZE))
            .text_color(cx.hull_theme().text_muted),
    )
}

pub(crate) fn select_trigger(button: Button, disabled: bool, cx: &gpui::App) -> Button {
    let theme = cx.hull_theme();
    button.focus_ring(false).when(!disabled, |button| {
        button
            .bg(theme.bg)
            .pointer_border(theme.border_strong, theme.text_muted, theme.bg)
            .focus_visible(move |style| {
                style.shadow(crate::theme::outer_focus_shadow(theme.focus, theme.bg))
            })
    })
}

#[derive(Clone, Copy)]
pub(crate) enum ActionVariant {
    Primary,
    Secondary,
    Outline,
    Destructive,
    Ghost,
    Icon,
    IconSquare,
}

#[derive(Clone, Copy)]
pub(crate) enum ActionSize {
    Small,
    Default,
}

pub(crate) fn apply_action_variant(button: Button, variant: ActionVariant) -> Button {
    match variant {
        ActionVariant::Primary => button.primary(),
        ActionVariant::Secondary => button.secondary(),
        ActionVariant::Outline => button.outline(),
        ActionVariant::Destructive => button.danger(),
        ActionVariant::Ghost | ActionVariant::Icon | ActionVariant::IconSquare => button.ghost(),
    }
}

pub(crate) fn action_button(
    id: impl Into<gpui::ElementId>,
    variant: ActionVariant,
    size: ActionSize,
) -> Button {
    let height = match size {
        ActionSize::Small => crate::theme::CONTROL_HEIGHT_SM,
        ActionSize::Default => crate::theme::CONTROL_HEIGHT,
    };
    let button = apply_action_variant(Button::new(id).small(), variant);
    if matches!(variant, ActionVariant::Icon) {
        button.size(px(height)).rounded_full()
    } else if matches!(variant, ActionVariant::IconSquare) {
        button
            .xsmall()
            .w(px(height))
            .h(px(height))
            .rounded(px(crate::theme::CONTROL_RADIUS))
    } else {
        button
            .h(px(height))
            .rounded(px(height / 2.))
            .px(px(crate::theme::spacing::SM))
    }
}

pub(crate) fn pill_button(button: Button) -> Button {
    use crate::theme::{CONTROL_HEIGHT, spacing};

    button
        .h(px(CONTROL_HEIGHT))
        .rounded(px(CONTROL_HEIGHT / 2.))
        .px(px(spacing::SM))
}

pub(crate) fn primary_action(id: &'static str) -> Button {
    action_button(id, ActionVariant::Primary, ActionSize::Default)
}

pub(crate) fn primary_inline_retry(
    button: Button,
    checking: bool,
    width: f32,
    cx: &gpui::App,
) -> Button {
    use crate::theme::META_SIZE;

    let theme = cx.hull_theme();
    let accent: gpui::Hsla = theme.accent.into();
    let label = if checking { "Checking…" } else { "Retry" };
    button
        .accessibility_label(label)
        .child(
            div()
                .text_size(px(META_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .small()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(accent)
                .foreground(theme.on_accent.into())
                .hover(cx.theme().tokens.button_primary_hover.into())
                .active(
                    accent.mix_oklab(theme.text.into(), crate::theme::BUTTON_ACTIVE_BASE_WEIGHT),
                ),
        )
        // GPUI's custom resting fill blends with transparency by default.
        .when(!checking, |button| button.bg(theme.accent))
        .map(pill_button)
        .w(px(width))
        .border_1()
        .border_color(theme.accent)
        .focus_ring(false)
        .focus(|style| style.border_2().border_color(theme.text))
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
        .when(keyboard_highlight, |row| {
            row.shadow(vec![
                gpui::BoxShadow::new(
                    gpui::Pixels::ZERO,
                    gpui::Pixels::ZERO,
                    cx.hull_theme().focus.into(),
                )
                .spread_radius(px(crate::theme::spacing::XXXS))
                .inset(),
            ])
        })
}

pub(crate) fn composer_menu_shell(
    id: &'static str,
    max_height: gpui::Pixels,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .max_h(max_height)
        .menu_content_style(cx)
        .flex()
        .flex_col()
        .menu_surface_style(cx)
}

pub(crate) fn page_title(text: impl IntoElement) -> gpui::Div {
    div()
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
                .child(
                    h_flex()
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
        .text_size(px(crate::theme::META_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(label);
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(crate::theme::spacing::XS))
        .child(label)
        .when_some(trailing, gpui::ParentElement::child)
}
