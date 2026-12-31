use crate::theme::ActiveHullTheme as _;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, MouseMoveEvent, ParentElement, RenderOnce,
    SharedString, StyleRefinement, Styled, Window, div, prelude::*, px,
};
use gpui_component::tooltip::{ManagedTooltipExt as _, Tooltip};
use gpui_component::{Placement, StyledExt};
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
    expanded: Option<bool>,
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
    sidebar: bool,
    children: Vec<AnyElement>,
}

impl HullRow {
    pub(crate) fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            selected: false,
            interaction_feedback: true,
            radio_checked: None,
            expanded: None,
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
            sidebar: false,
            children: Vec::new(),
        }
    }

    /// A row in a sidebar: tinted over the see-through surface, with its tooltip to the side, clear
    /// of the rows below it.
    pub(crate) fn sidebar(id: impl Into<ElementId>) -> Self {
        Self {
            sidebar: true,
            ..Self::new(id)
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

    pub(crate) fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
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
        let theme = if self.sidebar {
            cx.hull_theme().on_sidebar()
        } else {
            cx.hull_theme()
        };
        let base = div().id(self.id).flex().items_start().test_support();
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
            if let Some(expanded) = self.expanded {
                row = row.aria_expanded(expanded);
            }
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
            let build = move |window: &mut Window, cx: &mut App| {
                Tooltip::new(label.clone()).build(window, cx)
            };
            row = if self.sidebar {
                row.managed_tooltip_at(Placement::Right, build)
            } else {
                row.tooltip(build)
            };
        }
        if let Some(on_click) = self.on_click {
            // Disclosure buttons stay mounted: GPUI already clicks on key release.
            // Activating on key down as well would immediately undo the toggle.
            if keyboard_activatable && self.expanded.is_none() {
                let enter_click = on_click.clone();
                row = row.on_key_down(move |event, window, cx| {
                    if crate::components::is_plain_activation(event) {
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
