//! The composer's one-time glide from its welcome position down to the bottom of the chat.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, point, px,
};

/// Lays its child out at the docked position, then paints it `from_top - docked top` away,
/// shrinking that distance to nothing as `progress` goes from 0 to 1. Paint and hit testing follow
/// the offset. Reduce Motion never reaches it: the glide is not started.
pub(super) struct Glide {
    child: AnyElement,
    from_top: Pixels,
    progress: f32,
}

impl Glide {
    pub(super) fn new(child: impl IntoElement, from_top: Pixels) -> Self {
        Self {
            child: child.into_any_element(),
            from_top,
            progress: 0.,
        }
    }

    pub(super) fn progress(mut self, progress: f32) -> Self {
        self.progress = progress.clamp(0., 1.);
        self
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset = point(
            px(0.),
            (self.from_top - bounds.top()) * (1. - self.progress),
        );
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
