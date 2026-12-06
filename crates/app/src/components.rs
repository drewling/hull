use crate::theme::ActiveHullTheme as _;
use gpui::{FontWeight, IntoElement, div, prelude::*, px};
use gpui_component::{
    Disableable, ElementExt as _, FocusableExt as _, Sizable, StyledExt as _, ThemeStyled as _,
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
            ActionVariant::Default,
            ActionSize::Default,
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
                style.shadow(vec![crate::theme::outer_focus_shadow(theme.focus)])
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
            style.shadow(vec![crate::theme::outer_focus_shadow(theme.focus)])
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

/// Code larger than this is shown as plain text so highlighting stays cheap on the UI thread.
pub(crate) const MAX_CODE_BLOCK_HIGHLIGHT_BYTES: usize = 16 * 1024;

/// A vertical scroll region with a scrollbar over a caller-owned handle, laid out like
/// `overflow_y_scrollbar()` (which keeps its handle private). `content` carries the
/// caller's size and children.
pub(crate) fn scroll_region_y(
    id: &'static str,
    handle: &gpui::ScrollHandle,
    mut content: gpui::Div,
) -> impl IntoElement {
    use gpui::{Overflow, PointRefinement, StyleRefinement};
    use gpui_component::scroll::{Scrollbar, ScrollbarAxis};
    let style = content.style();
    let root_style = StyleRefinement {
        size: style.size.clone(),
        min_size: style.min_size.clone(),
        max_size: style.max_size.clone(),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis: style.flex_basis,
        align_self: style.align_self,
        overflow: PointRefinement {
            x: None,
            y: Some(Overflow::Hidden),
        },
        ..Default::default()
    };
    // The wrapper holds the maximum height; left on the content it would stop it overflowing.
    content.style().max_size.height = None;
    let content = content
        .id((gpui::ElementId::from(id), "content"))
        .flex_none()
        .h_auto()
        .min_h_full();
    let area = div()
        .id((gpui::ElementId::from(id), "area"))
        .size_full()
        .flex()
        .flex_col()
        .track_scroll(handle)
        .overflow_y_scroll()
        .child(content);
    div()
        .id(id)
        .size_full()
        .refine_style(&root_style)
        .relative()
        .flex()
        .flex_col()
        .child(gpui_kit::base::ScrollBounce::new(
            (gpui::ElementId::from(id), "bounce"),
            handle,
            area,
        ))
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(handle)
                    .id((gpui::ElementId::from(id), "scrollbar"))
                    .axis(ScrollbarAxis::Vertical)
                    .viewport_from_layout(),
            ),
        )
}

/// Scrolls only as far as needed to bring `bounds` inside the viewport with `inset` to spare.
fn reveal_scroll_bounds(
    scroll: &gpui::ScrollHandle,
    bounds: gpui::Bounds<gpui::Pixels>,
    inset: gpui::Pixels,
) -> bool {
    let viewport = scroll.bounds();
    let delta = if bounds.top() < viewport.top() + inset {
        viewport.top() + inset - bounds.top()
    } else if bounds.bottom() > viewport.bottom() - inset {
        viewport.bottom() - inset - bounds.bottom()
    } else {
        px(0.)
    };
    let mut offset = scroll.offset();
    let next_y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
    if next_y == offset.y {
        return false;
    }
    offset.y = next_y;
    scroll.set_offset(offset);
    true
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
            if reveal_scroll_bounds(scroll, bounds, px(FOCUS_REVEAL_INSET)) {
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
mod disclosure;
mod list_state;
mod toggle;
pub(crate) use disclosure::{DisclosureChevron, DisclosureReveal};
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

pub(crate) fn select_trigger(
    id: impl Into<gpui::ElementId>,
    disabled: bool,
    cx: &gpui::App,
) -> Button {
    let theme = cx.hull_theme();
    style_action_button(
        Button::new(id).dropdown_caret(true),
        ActionVariant::Quiet,
        ActionSize::Default,
    )
    .focus_ring(false)
    .rounded(px(crate::theme::SURFACE_RADIUS))
    .border_1()
    .border_color(theme.border)
    .when(!disabled, |button| {
        button
            .pointer_border(
                theme.border_strong,
                theme.text_muted,
                (theme.bg, theme.bg),
                gpui_component::button::PointerBorderPlacement::Inside,
            )
            .focus_visible(move |style| {
                style.shadow(vec![crate::theme::outer_focus_shadow(theme.focus)])
            })
    })
}

#[derive(Clone, Copy)]
pub(crate) enum ActionVariant {
    /// FigCraft `Control / Button` tone Primary (glass).
    Primary,
    /// FigCraft tone Default (glass).
    Default,
    /// FigCraft tone Destructive (glass).
    Destructive,
    /// FigCraft composer selector and attach controls (glass).
    Selector,
    /// FigCraft tone Quiet: solid, never glass.
    Quiet,
    /// Quiet, round icon-only.
    Icon,
    /// Quiet, square icon-only.
    QuietIcon,
}

#[derive(Clone, Copy)]
pub(crate) enum ActionSize {
    Small,
    Default,
}

/// A button of this tone whose size and shape the caller sets itself.
pub(crate) fn variant_button(id: impl Into<gpui::ElementId>, variant: ActionVariant) -> Button {
    apply_action_variant(Button::new(id), variant)
}

fn apply_action_variant(button: Button, variant: ActionVariant) -> Button {
    match variant {
        ActionVariant::Primary => button.primary().glass(),
        ActionVariant::Default => button.outline().glass(),
        ActionVariant::Destructive => button.danger().glass(),
        ActionVariant::Selector => button.ghost().glass(),
        ActionVariant::Quiet | ActionVariant::QuietIcon | ActionVariant::Icon => button.ghost(),
    }
}

pub(crate) fn action_button(
    id: impl Into<gpui::ElementId>,
    variant: ActionVariant,
    size: ActionSize,
) -> Button {
    style_action_button(Button::new(id), variant, size)
}

pub(crate) fn style_action_button(
    button: Button,
    variant: ActionVariant,
    size: ActionSize,
) -> Button {
    let height = match size {
        ActionSize::Small => crate::theme::CONTROL_HEIGHT_SM,
        ActionSize::Default => crate::theme::CONTROL_HEIGHT,
    };
    let button = match size {
        ActionSize::Small => button.small(),
        ActionSize::Default => button.with_size(gpui_component::Size::Medium),
    };
    let button = apply_action_variant(button, variant);
    if matches!(variant, ActionVariant::Icon) {
        button.size(px(height)).rounded_full()
    } else if matches!(variant, ActionVariant::QuietIcon) {
        button
            .xsmall()
            .w(px(height))
            .h(px(height))
            .rounded(px(crate::theme::CONTROL_RADIUS))
    } else {
        let button = button.h(px(height)).rounded(px(height / 2.));
        if matches!((variant, size), (ActionVariant::Default, ActionSize::Small)) {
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

/// The clickable, non-focusable wrapper every menu row sits in. `checked` is
/// `Some` for radio rows and `None` for plain items.
pub(crate) fn menu_row_button(
    id: impl Into<gpui::ElementId>,
    checked: Option<bool>,
    label: impl Into<gpui::SharedString>,
) -> gpui_kit::base::Button {
    gpui_kit::base::Button::new(id)
        .role(if checked.is_some() {
            gpui::Role::MenuItemRadio
        } else {
            gpui::Role::MenuItem
        })
        .when_some(checked, |row, on| row.aria_toggled(on.into()))
        .accessibility_label(label)
        .focusable(false)
        .tab_stop(false)
        .w_full()
}

pub(crate) fn composer_menu_row_focus<T: gpui::Styled>(row: T, cx: &gpui::App) -> T {
    row.shadow(vec![crate::theme::inset_focus_shadow(
        cx,
        px(crate::theme::spacing::XXXS),
    )])
}

pub(crate) fn composer_menu_shell(
    id: &'static str,
    window: &gpui::Window,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    let glass = gpui_component::menu::menu_glass(window, format!("{id}-glass"), cx);
    div()
        .id(id)
        .min_h_0()
        .menu_content_style(cx)
        .flex()
        .flex_col()
        .menu_surface_style(cx)
        .relative()
        .when(glass.is_some(), |shell| shell.bg(gpui::transparent_black()))
        .children(glass)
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
                .on_prepaint(|bounds, window, cx| {
                    gpui_kit::base::Root::observe_content_obstruction(bounds, false, window, cx);
                })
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
}
