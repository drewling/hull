use gpui::{
    AnyElement, App, ClickEvent, ElementId, ParentElement, RenderOnce, SharedString,
    StyleRefinement, Styled, Window, div, prelude::*,
};
use gpui_component::StyledExt;

use crate::theme::Theme;

type RowClickHandler = dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static;

/// A full-width interactive list row with Hull's square selection, hover, and focus treatment.
#[derive(IntoElement)]
pub(crate) struct HullRow {
    id: ElementId,
    theme: Theme,
    selected: bool,
    accessibility_label: Option<SharedString>,
    on_click: Option<Box<RowClickHandler>>,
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
            on_click: None,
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

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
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
        let mut row = theme.list_row(div().id(self.id), self.selected);
        row = row
            .refine_style(&self.style)
            .focus(|style| style.border_1().border_color(theme.focus));
        if let Some(label) = self.accessibility_label {
            row = row.aria_label(label);
        }
        if let Some(on_click) = self.on_click {
            row = row.on_click(move |event, window, cx| on_click(event, window, cx));
        }
        row = row.children(self.children);
        row
    }
}
