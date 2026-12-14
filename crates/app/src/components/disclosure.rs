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

/// Content that grows open on first mount unless the row was already open offscreen.
/// Render it once the section has been opened. `open(false)` springs it shut and, when the spring
/// settles, it renders nothing, so Thinking, tool details and groups share one close lifecycle.
#[derive(IntoElement)]
pub(crate) struct DisclosureReveal {
    id: ElementId,
    open: bool,
    animate: bool,
    content: gpui::AnyElement,
}

impl DisclosureReveal {
    pub(crate) fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            open: true,
            animate: true,
            content: content.into_any_element(),
        }
    }

    pub(crate) fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub(crate) fn animate(mut self, animate: bool) -> Self {
        self.animate = animate;
        self
    }
}

/// Keep the spring mounted at full height when restoring an open row, ready for the next close.
pub(crate) fn enter_progress(
    id: impl Into<ElementId>,
    open: bool,
    animate_entry: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let id = id.into();
    let mounted = window.use_keyed_state((id.clone(), "mounted"), cx, |_, _| !animate_entry);
    let target = if !open {
        0.0
    } else if cx.reduce_motion() || *mounted.read(cx) {
        1.0_f32
    } else {
        mounted.update(cx, |mounted, _| *mounted = true);
        window.request_animation_frame();
        0.0
    };
    spring(
        (id, "progress"),
        target,
        cx.theme().motion_tokens().spring_control,
        window,
        cx,
    )
}

impl RenderOnce for DisclosureReveal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let progress = enter_progress(self.id.clone(), self.open, self.animate, window, cx);
        if !self.open && progress == 0.0 {
            return gpui::div().into_any_element();
        }
        // Once open the content lays out normally, so it can fill its parent and track later size changes.
        if self.open && progress >= 1.0 {
            return self.content;
        }
        gpui_kit::base::MotionReveal::new(self.id, progress, self.content).into_any_element()
    }
}
