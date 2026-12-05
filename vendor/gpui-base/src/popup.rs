use std::{cell::Cell, rc::Rc};

use gpui::{
    Anchor, AnyElement, App, Bounds, Div, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, InteractiveElement, Interactivity, IntoElement, LayoutId, ParentElement,
    Pixels, Point, RenderOnce, StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas,
    deferred, div, prelude::FluentBuilder, px,
};

use crate::{Align, Placement, Positioner, ResolvedPosition, StyledExt as _};

/// Distance kept between a popup and the window edge.
const WINDOW_MARGIN: Pixels = px(8.);

type AnchorHiddenHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Deferred paint priority for interactive surfaces that must appear above dialogs.
pub const POPUP_PRIORITY: usize = 100;

#[derive(Default)]
struct PopupAnchorState {
    bounds: Bounds<Pixels>,
    captured: bool,
    side: Rc<Cell<Option<Placement>>>,
    viewport: Option<gpui::Size<Pixels>>,
    trigger_visible: bool,
}

impl PopupAnchorState {
    fn capture(&mut self, bounds: Bounds<Pixels>, match_width: bool, constrain_height: bool) -> bool {
        if self.captured && self.bounds != bounds {
            self.side.set(None);
        }
        let changed = !self.captured
            || (match_width && self.bounds.size.width != bounds.size.width)
            || (constrain_height && self.bounds != bounds);
        self.bounds = bounds;
        self.captured = true;
        changed
    }
}

struct MeasuredTrigger {
    child: AnyElement,
    state: Entity<PopupAnchorState>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    open: bool,
    constrain_height: bool,
    on_anchor_hidden: Option<AnchorHiddenHandler>,
}

impl IntoElement for MeasuredTrigger {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for MeasuredTrigger {
    type RequestLayoutState = (LayoutId, AnyElement);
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
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut child = std::mem::replace(&mut self.child, div().into_any_element());
        let layout = child.request_layout(window, cx);
        (layout, (layout, child))
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        frame: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let bounds = window.layout_bounds(frame.0);
        self.bounds.set(bounds);
        check_anchor_visibility(bounds, &self.state, &self.on_anchor_hidden, window, cx);
        let changed = self
            .state
            .update(cx, |state, _| state.capture(bounds, true, self.constrain_height));
        if changed && self.open {
            window.request_animation_frame();
        }
        frame.1.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        frame: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        frame.1.paint(window, cx);
    }
}

fn check_anchor_visibility(
    bounds: Bounds<Pixels>,
    state: &Entity<PopupAnchorState>,
    on_hidden: &Option<AnchorHiddenHandler>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(on_hidden) = on_hidden else { return };
    let visible = bounds.intersects(&window.content_mask().bounds);
    state.update(cx, |state, _| state.trigger_visible = visible);
    if !visible {
        let state = state.downgrade();
        let on_hidden = on_hidden.clone();
        window.defer(cx, move |window, cx| {
            if state
                .upgrade()
                .is_some_and(|state| !state.read(cx).trigger_visible)
            {
                on_hidden(window, cx);
            }
        });
    }
}

/// An unstyled trigger and anchored popup host.
///
/// `Popup` owns trigger measurement, anchor-point calculation, first-frame
/// synchronization, deferred rendering, and window-edge snapping. Callers own
/// open state, interaction, popup content, appearance, and motion.
#[derive(IntoElement)]
pub struct Popup {
    id: ElementId,
    base: gpui::Stateful<Div>,
    style: StyleRefinement,
    anchor: Anchor,
    offset: Pixels,
    horizontal_offset: Pixels,
    positioning_bounds: Option<Bounds<Pixels>>,
    match_trigger_width: bool,
    constrain_height: bool,
    minimum_chrome_height: Pixels,
    fallback_active: Option<Rc<Cell<bool>>>,
    notice_obstruction: bool,
    on_position: Option<Box<dyn Fn(ResolvedPosition, Bounds<Pixels>)>>,
    on_anchor_hidden: Option<AnchorHiddenHandler>,
    trigger: AnyElement,
    content: Option<AnyElement>,
}

impl Popup {
    pub fn new(id: impl Into<ElementId>, trigger: impl IntoElement) -> Self {
        let id = id.into();
        Self {
            base: div().id(id.clone()),
            id,
            style: StyleRefinement::default(),
            anchor: Anchor::TopLeft,
            offset: px(0.),
            horizontal_offset: px(0.),
            positioning_bounds: None,
            match_trigger_width: false,
            constrain_height: false,
            minimum_chrome_height: px(0.),
            fallback_active: None,
            notice_obstruction: false,
            on_position: None,
            on_anchor_hidden: None,
            trigger: trigger.into_any_element(),
            content: None,
        }
    }

    pub fn anchor(mut self, anchor: impl Into<Anchor>) -> Self {
        self.anchor = anchor.into();
        self
    }

    /// Gap from the trigger along the anchor's outward direction, zero by default.
    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset;
        self
    }

    pub(crate) fn horizontal_offset(mut self, offset: Pixels) -> Self {
        self.horizontal_offset = offset;
        self
    }

    pub(crate) fn positioning_bounds(mut self, bounds: Bounds<Pixels>) -> Self {
        self.positioning_bounds = Some(bounds);
        self
    }

    pub fn match_trigger_width(mut self, enabled: bool) -> Self {
        self.match_trigger_width = enabled;
        self
    }

    pub fn constrain_height(mut self, enabled: bool) -> Self {
        self.constrain_height = enabled;
        self
    }

    pub fn minimum_chrome_height(mut self, height: Pixels) -> Self {
        self.minimum_chrome_height = height;
        self
    }

    pub(crate) fn notice_obstruction(mut self) -> Self {
        self.notice_obstruction = true;
        self
    }

    pub fn fallback_active(mut self, active: Rc<Cell<bool>>) -> Self {
        self.fallback_active = Some(active);
        self
    }

    /// Observe resolved popup and trigger bounds before content prepaint.
    pub fn on_position(
        mut self,
        callback: impl Fn(ResolvedPosition, Bounds<Pixels>) + 'static,
    ) -> Self {
        self.on_position = Some(Box::new(callback));
        self
    }

    pub(crate) fn on_anchor_hidden(
        mut self,
        callback: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_anchor_hidden = Some(Rc::new(callback));
        self
    }

    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    pub fn resolved_corner(anchor: Anchor, trigger_bounds: Bounds<Pixels>) -> Point<Pixels> {
        match anchor {
            Anchor::TopLeft => trigger_bounds.origin,
            Anchor::TopCenter => trigger_bounds.top_center(),
            Anchor::TopRight => trigger_bounds.top_right(),
            Anchor::BottomLeft => Point {
                x: trigger_bounds.origin.x,
                y: trigger_bounds.origin.y - trigger_bounds.size.height,
            },
            Anchor::BottomCenter => Point {
                x: trigger_bounds.top_center().x,
                y: trigger_bounds.origin.y - trigger_bounds.size.height,
            },
            Anchor::BottomRight => Point {
                x: trigger_bounds.top_right().x,
                y: trigger_bounds.origin.y - trigger_bounds.size.height,
            },
            Anchor::LeftCenter | Anchor::RightCenter => trigger_bounds.origin,
        }
    }
}

fn anchor_placement(anchor: Anchor) -> (Placement, Align) {
    match anchor {
        Anchor::TopLeft => (Placement::Bottom, Align::Start),
        Anchor::TopCenter => (Placement::Bottom, Align::Center),
        Anchor::TopRight => (Placement::Bottom, Align::End),
        Anchor::BottomLeft => (Placement::Top, Align::Start),
        Anchor::BottomCenter => (Placement::Top, Align::Center),
        Anchor::BottomRight => (Placement::Top, Align::End),
        Anchor::LeftCenter => (Placement::Right, Align::Center),
        Anchor::RightCenter => (Placement::Left, Align::Center),
    }
}

impl Styled for Popup {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl InteractiveElement for Popup {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Popup {}

impl RenderOnce for Popup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state((self.id, "anchor"), cx, |_, _| PopupAnchorState::default());
        let viewport = window.viewport_size();
        state.update(cx, |state, _| {
            if state.viewport.is_some_and(|previous| previous != viewport) {
                state.side.set(None);
            }
            state.viewport = Some(viewport);
        });
        let anchor = self.anchor;
        let trigger_bounds = Rc::new(Cell::new(state.read(cx).bounds));
        let offset = self.offset;
        let match_trigger_width = self.match_trigger_width;
        let available = Positioner::available_size(window, WINDOW_MARGIN);
        let width = state.read(cx).bounds.size.width.min(available.width);
        let constrain_height = self.constrain_height;
        let frame = crate::positioner::frame_insets(
            window.window_decorations(),
            window.client_inset().unwrap_or(px(0.)),
        );
        let trigger = self.positioning_bounds.unwrap_or_else(|| state.read(cx).bounds);
        let root_content = window
            .root::<crate::Root>()
            .flatten()
            .and_then(|root| root.read(cx).content_bounds());
        let safe_top = root_content.map_or(frame.top, |bounds| bounds.top().max(frame.top));
        let safe_bottom = root_content.map_or(viewport.height - frame.bottom, |bounds| {
            bounds.bottom().min(viewport.height - frame.bottom)
        });
        let safe_height = (safe_bottom - safe_top - WINDOW_MARGIN * 2.).max(px(0.));
        let above = (trigger.top() - safe_top - WINDOW_MARGIN - offset).clamp(px(0.), safe_height);
        let below = (safe_bottom - WINDOW_MARGIN - trigger.bottom() - offset)
            .clamp(px(0.), safe_height);
        let fallback = above.max(below) < self.minimum_chrome_height;
        if let Some(active) = &self.fallback_active {
            let fallback = fallback && self.content.is_some();
            if active.replace(fallback) != fallback {
                window.request_animation_frame();
            }
        }
        let available_height = match state.read(cx).side.get() {
            Some(Placement::Top) => above,
            Some(Placement::Bottom) => below,
            _ => above.max(below),
        };
        let available_height = if fallback { safe_height } else { available_height };

        // A closed popup places nothing: it notes its trigger's bounds, for when
        // it opens, without asking for another frame.
        let has_content = self.content.is_some();
        let measurement = canvas(
            {
                let state = state.clone();
                let trigger_bounds = trigger_bounds.clone();
                let on_anchor_hidden = self.on_anchor_hidden.clone();
                move |bounds, window, cx| {
                    trigger_bounds.set(bounds);
                    check_anchor_visibility(bounds, &state, &on_anchor_hidden, window, cx);
                    let changed = state.update(cx, |state, _| {
                        state.capture(bounds, match_trigger_width, constrain_height)
                    });
                    if changed && has_content {
                        window.request_animation_frame();
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .top_0()
        .left_0();
        let root = if match_trigger_width {
            self.base.child(MeasuredTrigger {
                child: self.trigger,
                state: state.clone(),
                bounds: trigger_bounds.clone(),
                open: has_content,
                constrain_height,
                on_anchor_hidden: self.on_anchor_hidden,
            })
        } else {
            self.base.child(self.trigger).child(measurement)
        }
        .refine_style(&self.style);

        let Some(content) = self.content else {
            state.read(cx).side.set(None);
            return root;
        };
        if !state.read(cx).captured {
            return root;
        }

        let content = div()
            .id("popup-content-constraint")
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .max_w(available.width)
            .when(match_trigger_width, |this| this.w(width).max_w(width))
            .when(self.constrain_height, |this| this.max_h(available_height))
            .child(content);
        let (placement, align) = anchor_placement(anchor);
        let positioner = Positioner::side(self.positioning_bounds.unwrap_or_else(|| trigger_bounds.get()))
            .placement(placement)
            .align(align)
            .offset(offset)
            .horizontal_offset(self.horizontal_offset)
            .when(self.positioning_bounds.is_none(), |positioner| {
                positioner.tracked_side_bounds(trigger_bounds.clone())
            })
            .settled_side(state.read(cx).side.clone())
            .refresh_on_side(constrain_height);
        let positioner = if let Some(callback) = self.on_position {
            positioner.on_position(move |position| callback(position, trigger_bounds.get()))
        } else {
            positioner
        };
        root.child(
            deferred(
                positioner
                    .margin(WINDOW_MARGIN)
                    // The host blocks the mouse, so no caller has to remember:
                    // what a popup covers belongs to the popup.
                    .occlude()
                    .when(self.notice_obstruction, Positioner::occlude_popup)
                    .child(content),
            )
            .with_priority(POPUP_PRIORITY),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, Context, Render, px};

    #[test]
    fn resolved_corner_preserves_existing_anchor_math() {
        let bounds = Bounds {
            origin: Point::new(px(100.), px(100.)),
            size: gpui::Size::new(px(200.), px(50.)),
        };
        assert_eq!(
            Popup::resolved_corner(Anchor::TopCenter, bounds),
            Point::new(px(200.), px(100.))
        );
        assert_eq!(
            Popup::resolved_corner(Anchor::BottomRight, bounds),
            Point::new(px(300.), px(50.))
        );
    }

    struct ResizingHarness {
        height: Pixels,
        open: bool,
        notice_obstruction: bool,
        side: Rc<Cell<Option<Placement>>>,
    }

    impl Render for ResizingHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let side = self.side.clone();
            let popup = Popup::new("resizing-popup", div().size(px(20.)))
                .when(self.notice_obstruction, Popup::notice_obstruction)
                .on_position(move |position, _| side.set(position.placement));
            div()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .top(px(150.))
                        .left(px(50.))
                        .child(if self.open {
                            popup.content(div().w(px(80.)).h(self.height))
                        } else {
                            popup
                        }),
                )
        }
    }

    #[gpui::test]
    fn open_popup_keeps_its_side_when_content_changes(cx: &mut gpui::TestAppContext) {
        let side = Rc::new(Cell::new(None));
        let (view, window) = cx.add_window_view({
            let side = side.clone();
            move |_, _| ResizingHarness {
                height: px(20.),
                open: true,
                notice_obstruction: true,
                side,
            }
        });
        window.simulate_resize(gpui::size(px(400.), px(300.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        assert_eq!(side.get(), Some(Placement::Bottom));
        assert_eq!(
            window.update(|window, _| window.popup_obstructions().next().unwrap().size),
            gpui::size(px(80.), px(20.)),
        );
        view.update(window, |view, cx| {
            view.height = px(110.);
            cx.notify();
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(side.get(), Some(Placement::Bottom));
        assert_eq!(
            window.update(|window, _| window.popup_obstructions().next().unwrap().size.height),
            px(110.),
        );
        window.simulate_resize(gpui::size(px(400.), px(240.)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(side.get(), Some(Placement::Top));
        view.update(window, |view, cx| {
            view.open = false;
            cx.notify();
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.popup_obstructions().next().is_none());
        });
        view.update(window, |view, cx| {
            view.open = true;
            view.notice_obstruction = false;
            cx.notify();
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.popup_obstructions().next().is_none());
        });
        assert_eq!(side.get(), Some(Placement::Top));
    }

    struct Harness;

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Popup::new(
                "popup",
                div()
                    .debug_selector(|| "popup-trigger".into())
                    .size(px(100.)),
            )
            .content(
                div()
                    .debug_selector(|| "popup-content".into())
                    .size(px(20.)),
            )
        }
    }

    /// A caller that styles its own surface — a hover card, a dropdown — does
    /// not have to remember to block the mouse. The host does it, so the panel
    /// a popup covers stops reacting to a pointer that is over the popup.
    struct OcclusionHarness {
        background_hovered: Rc<Cell<bool>>,
        content_hovered: Rc<Cell<bool>>,
    }

    impl Render for OcclusionHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let background = self.background_hovered.clone();
            let content = self.content_hovered.clone();
            div()
                .relative()
                .size(px(200.))
                .child(
                    div()
                        .id("background")
                        .absolute()
                        .size_full()
                        .on_mouse_move(move |_, _, _| background.set(true)),
                )
                .child(
                    Popup::new("popup", div().size(px(100.))).content(
                        div()
                            .id("content")
                            .size(px(40.))
                            .on_mouse_move(move |_, _, _| content.set(true)),
                    ),
                )
        }
    }

    #[gpui::test]
    fn the_popup_surface_blocks_the_panel_it_covers(cx: &mut gpui::TestAppContext) {
        let background_hovered = Rc::new(Cell::new(false));
        let content_hovered = Rc::new(Cell::new(false));
        let (_, window) = cx.add_window_view({
            let background_hovered = background_hovered.clone();
            let content_hovered = content_hovered.clone();
            move |_, _| OcclusionHarness {
                background_hovered,
                content_hovered,
            }
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|window, cx| window.draw(cx).clear(cx));

        window.simulate_mouse_move(
            gpui::point(px(20.), px(110.)),
            None,
            gpui::Modifiers::default(),
        );
        assert!(!background_hovered.get());
        // The surface blocks what is behind it, not its own content: the
        // hitbox goes in ahead of the children, never over them.
        assert!(content_hovered.get());

        // The same pointer outside the surface still reaches the panel, so the
        // assertion above is about occlusion and not a dead listener.
        window.simulate_mouse_move(
            gpui::point(px(150.), px(180.)),
            None,
            gpui::Modifiers::default(),
        );
        assert!(background_hovered.get());
    }

    /// A popup that may open later.
    struct ClosedHarness {
        open: bool,
    }

    impl Render for ClosedHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let popup = Popup::new(
                "popup",
                div()
                    .debug_selector(|| "popup-trigger".into())
                    .size(px(100.)),
            );
            if self.open {
                popup.content(
                    div()
                        .debug_selector(|| "popup-content".into())
                        .size(px(20.)),
                )
            } else {
                popup
            }
        }
    }

    /// A closed popup notes its trigger's bounds without asking for another
    /// frame: a list of rows holding closed popups is not drawn again for
    /// each row that shows. Opened, it places its content at once.
    #[gpui::test]
    fn a_closed_popup_asks_for_no_frame_and_opens_at_once(cx: &mut gpui::TestAppContext) {
        let (view, window) = cx.add_window_view(|_, _| ClosedHarness { open: false });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(window.simulate_next_frame(cx), 0, "no frame was asked for");
        });

        view.update(window, |harness, cx| {
            harness.open = true;
            cx.notify();
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            window.debug_bounds("popup-content").unwrap().size,
            gpui::Size::new(px(20.), px(20.))
        );
    }

    struct CompactRootPopupHarness {
        position: Rc<Cell<Option<ResolvedPosition>>>,
    }

    impl Render for CompactRootPopupHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let position = self.position.clone();
            div().size_full().child(
                div().absolute().top(px(326.)).left(px(72.)).child(
                    Popup::new(
                        "compact-popup",
                        div()
                            .debug_selector(|| "compact-trigger".into())
                            .size(gpui::size(px(360.), px(24.))),
                    )
                    .anchor(Anchor::BottomLeft)
                    .offset(px(8.))
                    .constrain_height(true)
                    .on_position(move |resolved, _| position.set(Some(resolved)))
                    .content(
                        div()
                            .w(px(360.))
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .child(
                                div()
                                    .debug_selector(|| "compact-popup-groups".into())
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .child(div().h(px(400.))),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "compact-popup-footer".into())
                                    .h(px(24.))
                                    .flex_shrink_0(),
                            ),
                    ),
                ),
            )
        }
    }

    #[gpui::test]
    fn compact_popup_uses_root_content_bounds_and_keeps_its_footer_visible(
        cx: &mut gpui::TestAppContext,
    ) {
        let position = Rc::new(Cell::new(None));
        let captured_position = position.clone();
        let (root, window) = cx.add_window_view(move |window, cx| {
            let content = cx.new(|_| CompactRootPopupHarness {
                position: captured_position,
            });
            crate::Root::new(content, window, cx)
        });
        window.simulate_resize(gpui::size(px(760.), px(480.)));
        root.update(window, |root, cx| {
            root.set_content_bounds(
                Bounds::new(
                    Point::new(px(0.), px(38.)),
                    gpui::size(px(760.), px(442.)),
                ),
                cx,
            );
        });
        window.update(|window, cx| {
            for _ in 0..4 {
                window.draw(cx).clear(cx);
            }
        });

        let popup = position.get().expect("the compact popup is positioned").bounds;
        assert_eq!(popup.origin, Point::new(px(72.), px(46.)));
        assert_eq!(popup.size, gpui::size(px(360.), px(272.)));
        let groups = window.debug_bounds("compact-popup-groups").unwrap();
        let footer = window.debug_bounds("compact-popup-footer").unwrap();
        assert_eq!(groups.bottom(), footer.top());
        assert_eq!(footer.bottom(), popup.bottom());
        assert!(groups.size.height < px(400.));
    }

    #[gpui::test]
    fn trigger_capture_enables_deferred_content_on_the_next_frame(cx: &mut gpui::TestAppContext) {
        let (_, window) = cx.add_window_view(|_, _| Harness);
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(|window, cx| window.draw(cx).clear(cx));

        assert_eq!(
            window.debug_bounds("popup-trigger").unwrap().size,
            gpui::Size::new(px(100.), px(100.))
        );
        assert_eq!(
            window.debug_bounds("popup-content").unwrap().size,
            gpui::Size::new(px(20.), px(20.))
        );
    }
}
