//! One sidebar entry for both the rail and the expanded sidebar. Its geometry follows the open
//! `progress` (0 is the rail, 1 is expanded), so the icon moves and resizes while the label fades in.

use gpui::{
    AnyElement, Div, ElementId, FocusHandle, IntoElement, ParentElement, Rgba, SharedString,
    Styled, div, prelude::*, px,
};
use gpui_component::Icon;
use std::rc::Rc;

use crate::hull_row::HullRow;
use crate::sidebar::{
    SIDEBAR_RAIL_WIDTH, SIDEBAR_ROW_INSET, SIDEBAR_ROW_PAD_X, SIDEBAR_STATUS_GAP,
    SIDEBAR_TRAILING_INSET,
};
use crate::theme::{BODY_SIZE, CONTROL_RADIUS, ICON_SIZE, spacing};

type Activate = dyn Fn(&mut gpui::Window, &mut gpui::App) + 'static;

/// The rail button is a square sized so the icon sits centered in the rail.
const RAIL_BUTTON: f32 = SIDEBAR_RAIL_WIDTH - 2.0 * SIDEBAR_ROW_INSET;
/// The column a row's icon centres in, so labels line up with project names.
const ICON_COLUMN: f32 = ICON_SIZE + spacing::XXXS;

pub(super) fn lerp(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * progress
}

/// How open the sidebar is and which layout it is heading to. Clicks, focus and tooltips follow the
/// target, so they work from the first frame of a transition.
#[derive(Clone, Copy)]
pub(super) struct Morph {
    pub(super) progress: f32,
    pub(super) rail: bool,
}

pub(super) struct NavItem {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    accessibility_label: SharedString,
    tooltip: SharedString,
    morph: Morph,
    /// Height of the entry's slot in the rail and when expanded; the row is centered in it.
    slots: (f32, f32),
    /// Height of the row when expanded; in the rail it is the square button.
    expanded_row: f32,
    expanded_pad_right: f32,
    selected: bool,
    icon_color: Rgba,
    label_color: Option<Rgba>,
    trailing: Option<AnyElement>,
    badge: Option<(AnyElement, bool)>,
    focus: Option<FocusHandle>,
    on_click: Option<Rc<Activate>>,
    /// Clicks and focus belong to the rail button only; the expanded row hands them to `trailing`.
    rail_only_action: bool,
    /// Size of the visible row content, 1 at rest. The hit target keeps its usual size.
    content_scale: f32,
}

impl NavItem {
    pub(super) fn new(
        id: impl Into<ElementId>,
        icon: Icon,
        label: impl Into<SharedString>,
        morph: Morph,
        slots: (f32, f32),
        expanded_row: f32,
    ) -> Self {
        let label = label.into();
        Self {
            id: id.into(),
            icon,
            accessibility_label: label.clone(),
            tooltip: label.clone(),
            label,
            morph,
            slots,
            expanded_row,
            expanded_pad_right: 0.0,
            selected: false,
            icon_color: Rgba::default(),
            label_color: None,
            trailing: None,
            badge: None,
            focus: None,
            on_click: None,
            rail_only_action: false,
            content_scale: 1.0,
        }
    }

    pub(super) fn content_scale(mut self, scale: f32) -> Self {
        self.content_scale = scale;
        self
    }

    pub(super) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub(super) fn icon_color(mut self, color: Rgba) -> Self {
        self.icon_color = color;
        self
    }

    pub(super) fn label_color(mut self, color: Rgba) -> Self {
        self.label_color = Some(color);
        self
    }

    pub(super) fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = label.into();
        self
    }

    pub(super) fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = tooltip.into();
        self
    }

    pub(super) fn trailing(mut self, trailing: impl IntoElement, pad_right: f32) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self.expanded_pad_right = pad_right;
        self
    }

    /// A small mark in the corner of the rail button and at the end of the expanded row, kept
    /// when expanded only if `keep_expanded`.
    pub(super) fn badge(mut self, badge: impl IntoElement, keep_expanded: bool) -> Self {
        self.badge = Some((badge.into_any_element(), keep_expanded));
        self
    }

    /// For an entry whose own card says what the rail icon is.
    pub(super) fn without_tooltip(mut self) -> Self {
        self.tooltip = SharedString::default();
        self
    }

    pub(super) fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub(super) fn on_click(
        mut self,
        on_click: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(on_click));
        self
    }

    pub(super) fn rail_only_action(mut self) -> Self {
        self.rail_only_action = true;
        self
    }

    pub(super) fn render(self) -> Div {
        let progress = self.morph.progress;
        let rail_like = self.morph.rail;
        let actionable = !self.rail_only_action || rail_like;
        let scale = self.content_scale;
        let icon = self
            .icon
            .size(px(ICON_SIZE * scale))
            .text_color(self.icon_color);
        let icon_column = div()
            .debug_selector(|| format!("{}-icon", self.id))
            .w(px(ICON_COLUMN * scale))
            .flex_none()
            .flex()
            .justify_center()
            .child(icon);
        let mut row = HullRow::sidebar(self.id)
            .selected(self.selected)
            .accessibility_label(self.accessibility_label)
            .w_full()
            .h(px(lerp(RAIL_BUTTON, self.expanded_row, progress)))
            .flex()
            .items_center()
            .relative()
            .overflow_hidden()
            .pl(px(lerp(
                (RAIL_BUTTON - ICON_COLUMN) / 2.0,
                SIDEBAR_ROW_PAD_X - spacing::XXXS,
                progress,
            ) * scale))
            .pr(px(lerp(0.0, self.expanded_pad_right, progress)))
            .rounded(px(CONTROL_RADIUS))
            .text_size(px(BODY_SIZE * scale));
        if rail_like && !self.tooltip.is_empty() {
            row = row.tooltip(self.tooltip);
        }
        if actionable {
            if let Some(focus) = &self.focus {
                row = row.track_focus(focus).focusable();
            }
            if let Some(on_click) = self.on_click {
                row = row.on_click(move |_, window, cx| on_click(window, cx));
            }
        }
        let label = div()
            .min_w_0()
            .flex_1()
            .ml(px(lerp(0.0, SIDEBAR_STATUS_GAP, progress) * scale))
            .opacity(progress)
            .whitespace_nowrap()
            .text_ellipsis()
            .overflow_hidden()
            .when_some(self.label_color, |label, color| label.text_color(color))
            .child(self.label);
        let row = row
            .child(icon_column)
            .child(label)
            // Fully closed, the clipped trailing control would still be a keyboard stop.
            .when_some(
                self.trailing.filter(|_| progress > 0. || !rail_like),
                |row, trailing| row.child(div().flex_none().opacity(progress).child(trailing)),
            )
            .when_some(self.badge, |row, (badge, keep_expanded)| {
                let dot = crate::theme::STATUS_DOT_SIZE;
                row.child(
                    div()
                        .absolute()
                        .top(px(lerp(
                            spacing::XXS,
                            (self.expanded_row - dot) / 2.0,
                            progress,
                        )))
                        .right(px(lerp(spacing::XXS, SIDEBAR_TRAILING_INSET, progress)))
                        .opacity(if keep_expanded { 1.0 } else { 1.0 - progress })
                        .child(badge),
                )
            });
        div()
            .w_full()
            .h(px(lerp(self.slots.0, self.slots.1, progress)))
            .flex_none()
            .flex()
            .items_center()
            .px(px(SIDEBAR_ROW_INSET))
            .child(row)
    }
}
