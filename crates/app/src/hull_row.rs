use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, FocusHandle, MouseMoveEvent, ParentElement,
    RenderOnce, SharedString, StyleRefinement, Styled, Window, div, prelude::*, px,
};
use gpui_component::StyledExt;
use gpui_component::tooltip::Tooltip;

use crate::theme::Theme;

type RowClickHandler = dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static;
type RowMouseMoveHandler = dyn Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static;

/// A full-width interactive list row with Hull's square selection, hover, and focus treatment.
#[derive(IntoElement)]
pub(crate) struct HullRow {
    id: ElementId,
    theme: Theme,
    selected: bool,
    accessibility_label: Option<SharedString>,
    tooltip: Option<SharedString>,
    on_click: Option<Box<RowClickHandler>>,
    on_mouse_move: Option<Box<RowMouseMoveHandler>>,
    focus_handle: Option<FocusHandle>,
    focusable: bool,
    keyboard_focused: bool,
    group: Option<SharedString>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl HullRow {
    pub(crate) fn new(id: impl Into<ElementId>, theme: &Theme) -> Self {
        Self {
            id: id.into(),
            theme: *theme,
            selected: false,
            accessibility_label: None,
            tooltip: None,
            on_click: None,
            on_mouse_move: None,
            focus_handle: None,
            focusable: false,
            keyboard_focused: false,
            group: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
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
        self.on_click = Some(Box::new(handler));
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
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let mut row = theme.list_row(div().id(self.id).flex().items_center(), self.selected);
        if let Some(group) = self.group {
            row = row.group(group);
        }
        row = row.refine_style(&self.style);
        if let Some(on_mouse_move) = self.on_mouse_move {
            row = row.on_mouse_move(move |event, window, cx| on_mouse_move(event, window, cx));
        }
        if let Some(focus_ring) = keyboard_focus_ring(&theme, self.keyboard_focused) {
            row = row.shadow(vec![focus_ring]);
        }
        if self.focusable || self.focus_handle.is_some() {
            row = row.focusable().tab_stop(true);
            if let Some(focus_handle) = self.focus_handle {
                row = row.track_focus(&focus_handle);
            }
            row = row.focus_visible(|style| {
                style.shadow(vec![keyboard_focus_ring(&theme, true).expect("focus ring")])
            });
        }
        if let Some(label) = self.accessibility_label {
            row = row.aria_label(label);
        }
        if let Some(label) = self.tooltip {
            row = row.tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx));
        }
        if let Some(on_click) = self.on_click {
            row = row.on_click(move |event, window, cx| on_click(event, window, cx));
        }
        row = row.children(self.children);
        row
    }
}

fn keyboard_focus_ring(theme: &Theme, keyboard_focused: bool) -> Option<BoxShadow> {
    keyboard_focused.then(|| {
        BoxShadow::new(px(0.), px(0.), theme.focus.into())
            .spread_radius(px(1.))
            .inset()
    })
}

#[cfg(test)]
mod tests {
    use super::{HullRow, keyboard_focus_ring};
    use crate::theme::Theme;
    use gpui::{FocusHandle, IntoElement, Render, WindowAppearance, div, prelude::*, px};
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
                    HullRow::new(
                        "focusable-hull-row",
                        &Theme::for_appearance(WindowAppearance::Light, false),
                    )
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
        test_cx.update(gpui_kit::init);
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
    fn keyboard_focused_row_uses_inset_ring_without_focus_handle() {
        let theme = Theme::for_appearance(WindowAppearance::Light, false);
        assert!(keyboard_focus_ring(&theme, false).is_none());
        let ring = keyboard_focus_ring(&theme, true)
            .expect("keyboard-focused rows need a ring even without a FocusHandle");

        assert!(ring.inset);
        assert_eq!(ring.spread_radius, px(1.));
        assert_eq!(ring.color, theme.focus.into());
    }
}
