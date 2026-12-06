//! The measured application content region and the popups that cover it, per window.
//!
//! Toasts place themselves inside the content region and around open popups, so the
//! shell reports its bounds and notice-sensitive popups report theirs here.

use gpui::{
    AnyElement, App, Bounds, Context, Element, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Render, Window,
};
use gpui_kit::base::{PopoverState, Root, RootPlugin};

#[derive(Default)]
pub(crate) struct ContentRegion {
    bounds: Option<Bounds<Pixels>>,
    popups: Vec<Bounds<Pixels>>,
    pending_popups: Vec<Bounds<Pixels>>,
}

impl RootPlugin for ContentRegion {
    fn has_open_layers(&self, _: &App) -> bool {
        false
    }
}

impl Render for ContentRegion {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl ContentRegion {
    pub(crate) fn register(cx: &mut App) {
        Root::register_plugin(cx, |_, _| Self::default());
    }

    fn get(window: &Window, cx: &App) -> Option<gpui::Entity<Self>> {
        window.root::<Root>().flatten()?.read(cx).plugin::<Self>()
    }

    /// The application content region, excluding persistent navigation.
    pub(crate) fn bounds(window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        Self::get(window, cx)?.read(cx).bounds
    }

    /// Visible bounds of the notice-sensitive popups from the last completed frame.
    pub(crate) fn popups(window: &Window, cx: &App) -> Vec<Bounds<Pixels>> {
        Self::get(window, cx).map_or_else(Vec::new, |region| region.read(cx).popups.clone())
    }

    /// Record the content region during prepaint and start collecting this frame's popups.
    pub(crate) fn begin(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let Some(region) = Self::get(window, cx) else {
            return;
        };
        region.update(cx, |region, cx| {
            if region.bounds != Some(bounds) {
                region.bounds = Some(bounds);
                cx.notify();
            }
            region.pending_popups.clear();
        });
        // Popups prepaint as deferred draws after the shell, so publish once the frame is done.
        let region = region.downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = region.update(cx, |region, cx| {
                if region.popups != region.pending_popups {
                    region.popups = region.pending_popups.clone();
                    cx.notify();
                }
            });
        });
    }

    /// Wrap a popover's content builder so toasts avoid the popup's bounds.
    pub(crate) fn popup<E: IntoElement>(
        content: impl FnOnce(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> E,
    ) -> impl FnOnce(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> PopupObstruction
    {
        move |state, window, cx| {
            PopupObstruction(Some(content(state, window, cx).into_any_element()))
        }
    }
}

pub(crate) struct PopupObstruction(Option<AnyElement>);

impl Element for PopupObstruction {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.as_mut().unwrap().request_layout(window, cx), ())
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
        let visible = bounds.intersect(&window.content_mask().bounds);
        if visible.size.width > gpui::px(0.)
            && visible.size.height > gpui::px(0.)
            && let Some(region) = ContentRegion::get(window, cx)
        {
            region.update(cx, |region, _| region.pending_popups.push(visible));
        }
        self.0.as_mut().unwrap().prepaint(window, cx);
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
        self.0.as_mut().unwrap().paint(window, cx);
    }
}

/// A deferred child that keeps the clip of the place it was declared, so a popup scrolled
/// out of its container cannot take clicks there.
pub(crate) struct ClippedDeferred {
    child: Option<AnyElement>,
    priority: usize,
}

pub(crate) fn clipped_deferred(child: impl IntoElement, priority: usize) -> ClippedDeferred {
    ClippedDeferred {
        child: Some(child.into_any_element()),
        priority,
    }
}

impl Element for ClippedDeferred {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.as_mut().unwrap().request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let child = self.child.take().unwrap();
        let offset = window.element_offset();
        let mask = window.content_mask();
        window.defer_draw(child, offset, self.priority, Some(mask));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}
