use gpui::{App, ElementId, IntoElement, RenderOnce, Rgba, Styled as _, Window, px};
use gpui_component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::base::spring;

/// A chevron that points right when closed and turns down on a spring when its section opens.
#[derive(IntoElement)]
pub(crate) struct DisclosureChevron {
    id: ElementId,
    open: bool,
    size: f32,
    color: Option<Rgba>,
}

impl DisclosureChevron {
    pub(crate) fn new(id: impl Into<ElementId>, open: bool, size: f32) -> Self {
        Self {
            id: id.into(),
            open,
            size,
            color: None,
        }
    }

    pub(crate) fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for DisclosureChevron {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let turn = spring(
            (self.id, "turn"),
            if self.open {
                0.0_f32
            } else {
                -std::f32::consts::FRAC_PI_2
            },
            cx.theme().motion_tokens().spring_control,
            window,
            cx,
        );
        let icon = Icon::new(IconName::ChevronDown)
            .rotate(gpui::Radians(turn))
            .size(px(self.size));
        match self.color {
            Some(color) => icon.text_color(color),
            None => icon,
        }
    }
}
