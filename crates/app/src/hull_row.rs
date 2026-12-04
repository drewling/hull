use crate::theme::ActiveHullTheme as _;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, MouseMoveEvent, ParentElement, RenderOnce,
    SharedString, StyleRefinement, Styled, Window, div, prelude::*, px,
};
use gpui_component::tooltip::ManagedTooltipExt as _;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ElementExt as _, StyledExt};
use gpui_kit::TestSupportExt;
use std::rc::Rc;

type RowClickHandler = dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static;
type RowMouseMoveHandler = dyn Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static;

/// A full-width interactive list row with Hull's square selection, hover, and focus treatment.
#[derive(IntoElement)]
pub(crate) struct HullRow {
    id: ElementId,
    selected: bool,
    interaction_feedback: bool,
    radio_checked: Option<bool>,
    accessibility_label: Option<SharedString>,
    tooltip: Option<SharedString>,
    on_click: Option<Rc<RowClickHandler>>,
    on_mouse_move: Option<Box<RowMouseMoveHandler>>,
    focus_handle: Option<FocusHandle>,
    focusable: bool,
    keyboard_focused: bool,
    hover_background: Option<gpui::Rgba>,
    filled_focus: bool,
    group: Option<SharedString>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl HullRow {
    pub(crate) fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            selected: false,
            interaction_feedback: true,
            radio_checked: None,
            accessibility_label: None,
            tooltip: None,
            on_click: None,
            on_mouse_move: None,
            focus_handle: None,
            focusable: false,
            keyboard_focused: false,
            hover_background: None,
            filled_focus: false,
            group: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub(crate) fn interaction_feedback(mut self, enabled: bool) -> Self {
        self.interaction_feedback = enabled;
        self
    }

    pub(crate) fn radio(mut self, checked: bool) -> Self {
        self.radio_checked = Some(checked);
        self
    }

    pub(crate) fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub(crate) fn tooltip(mut self, label: impl Into<SharedString>) -> Self {
        self.tooltip = Some(label.into());
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    pub(crate) fn on_mouse_move(
        mut self,
        handler: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_mouse_move = Some(Box::new(handler));
        self
    }

    pub(crate) fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle.clone());
        self
    }

    pub(crate) fn focusable(mut self) -> Self {
        self.focusable = true;
        self
    }

    pub(crate) fn keyboard_focused(mut self, keyboard_focused: bool) -> Self {
        self.keyboard_focused = keyboard_focused;
        self
    }

    pub(crate) fn filled_focus(mut self) -> Self {
        self.filled_focus = true;
        self
    }

    pub(crate) fn hover_background(mut self, color: gpui::Rgba) -> Self {
        self.hover_background = Some(color);
        self
    }

    pub(crate) fn group(mut self, group: impl Into<SharedString>) -> Self {
        self.group = Some(group.into());
        self
    }
}

impl ParentElement for HullRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Styled for HullRow {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HullRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let button = self.on_click.is_some() && self.radio_checked.is_none();
        let keyboard_activatable = button && (self.focusable || self.focus_handle.is_some());
        let theme = cx.hull_theme();
        let base = div()
            .id(self.id)
            .flex()
            .items_start()
            .when(self.on_click.is_some(), |row| {
                row.on_prepaint(gpui_kit::base::Root::observe_actionable_bounds)
            })
            .test_support();
        let mut row = if !self.interaction_feedback {
            base.w_full().rounded_none()
        } else if let Some(color) = self.hover_background {
            base.w_full()
                .rounded_none()
                .hover(move |style| style.bg(color))
                .active(move |style| style.bg(theme.selected))
        } else {
            theme.list_row(base, self.selected)
        };
        if let Some(checked) = self.radio_checked {
            row = row
                .role(gpui::Role::RadioButton)
                .aria_toggled(gpui::Toggled::from(checked))
                .aria_selected(checked);
        }
        if button {
            row = row.role(gpui::Role::Button);
        }
        if let Some(group) = self.group {
            row = row.group(group);
        }
        row = row.refine_style(&self.style);
        if let Some(on_mouse_move) = self.on_mouse_move {
            row = row.on_mouse_move(move |event, window, cx| on_mouse_move(event, window, cx));
        }
        if self.keyboard_focused {
            row = row.shadow(vec![crate::theme::inset_focus_shadow(cx, px(1.))]);
        }
        if self.focusable || self.focus_handle.is_some() {
            row = row.focusable().tab_stop(true);
            if let Some(focus_handle) = self.focus_handle {
                row = row.track_focus(&focus_handle);
            }
            row = if self.filled_focus {
                let ring = crate::theme::inset_focus_shadow(cx, px(crate::theme::spacing::XXXS));
                row.focus_visible(move |style| style.bg(theme.hover).shadow(vec![ring]))
            } else {
                row.focus_visible(crate::theme::inset_focus_ring(cx))
            };
        }
        if let Some(label) = self.accessibility_label {
            row = row.aria_label(label);
        }
        if let Some(label) = self.tooltip {
            row = row
                .managed_tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx));
        }
        if let Some(on_click) = self.on_click {
            if keyboard_activatable {
                let enter_click = on_click.clone();
                row = row.on_key_down(move |event, window, cx| {
                    if !event.is_held
                        && !event.keystroke.modifiers.modified()
                        && matches!(
                            event.keystroke.key.to_ascii_lowercase().as_str(),
                            "enter" | "space"
                        )
                    {
                        enter_click(&ClickEvent::default(), window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                });
            }
            row = row.on_click(move |event, window, cx| on_click(event, window, cx));
        }
        row.children(self.children)
    }
}

#[cfg(test)]
mod tests {
    use super::HullRow;
    use crate::theme::Theme;
    use gpui::{FocusHandle, IntoElement, Render, Rgba, WindowAppearance, div, prelude::*};
    use std::{cell::RefCell, rc::Rc};

    struct HullRowFocusHarness {
        row: FocusHandle,
        after: FocusHandle,
    }

    impl Render for HullRowFocusHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .child(
                    HullRow::new("focusable-hull-row")
                        .track_focus(&self.row)
                        .child("Sidebar row"),
                )
                .child(
                    div()
                        .id("next-focus-row")
                        .track_focus(&self.after)
                        .tab_stop(true)
                        .child("Next row"),
                )
        }
    }

    #[gpui::test]
    fn hull_row_focus_handle_participates_in_deterministic_tab_cycle(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(crate::theme::init_test_app);
        let focus_stops = Rc::new(RefCell::new(Vec::new()));
        let focus_stops_for_window = focus_stops.clone();
        let (_root, window) = test_cx.add_window_view(move |window, cx| {
            let row = cx.focus_handle().tab_stop(true);
            let after = cx.focus_handle().tab_stop(true);
            *focus_stops_for_window.borrow_mut() =
                [("Sidebar row", row.clone()), ("Next row", after.clone())].into();
            let content = cx.new(|_| HullRowFocusHarness { row, after });
            gpui_kit::base::Root::new(content, window, cx)
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let stops = focus_stops.borrow().clone();
        window.update(|window, cx| stops[0].1.focus(window, cx));

        crate::focus_test_support::assert_tab_cycle(window, &stops, 0);
    }

    #[test]
    fn light_keyboard_focus_ring_exceeds_three_to_one_on_selected_rows() {
        let theme = Theme::for_appearance(WindowAppearance::Light, false);
        let luminance = |color: Rgba| {
            let linear = |channel: f32| {
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
        };
        let ring = luminance(theme.focus);
        let selected = luminance(theme.selected);
        let contrast = (ring.max(selected) + 0.05) / (ring.min(selected) + 0.05);

        assert!(contrast >= 3.0, "focus ring contrast was {contrast:.2}:1");
    }
}
