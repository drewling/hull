use std::{cell::Cell, rc::Rc};

use gpui::{
    Anchor, AnyElement, App, Context, DismissEvent, ElementId, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyBinding, MouseButton, ParentElement as _,
    Render, RenderOnce, Role, StatefulInteractiveElement as _, StyleRefinement, Styled,
    Subscription, Window, div, prelude::FluentBuilder as _,
};

use crate::{
    DeferredPopover, GlobalState, Popup, ResolvedPosition, Selectable, StyledExt as _,
    actions::{Cancel, Confirm},
};

const CONTEXT: &str = "Popover";
const CONTENT_CONTEXT: &str = "PopoverContent";

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("space", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTENT_CONTEXT)),
        // The content is still a descendant of the trigger's dispatch node.
        // Leave activation to its controls, not the trigger or an outer dialog.
        // More deeply scoped input bindings retain precedence.
        KeyBinding::new("enter", gpui::NoAction, Some(CONTENT_CONTEXT)),
        KeyBinding::new("space", gpui::NoAction, Some(CONTENT_CONTEXT)),
    ]);
}

type OpenChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;
type OpenGuard = Rc<dyn Fn(&Window, &App) -> bool>;
type OpenFallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// State and focus lifecycle for an unstyled popover.
///
/// Applications own trigger/content construction, positioning, appearance, and
/// animation. This state owns the controlled open lifecycle, dismissal, focus
/// capture and restoration, and deferred-popup registration.
pub struct PopoverState {
    focus_handle: FocusHandle,
    tracked_focus_handle: Option<FocusHandle>,
    associated_focus_handle: Option<FocusHandle>,
    previous_focus_handle: Option<FocusHandle>,
    open: bool,
    on_open_change: Option<OpenChangeHandler>,
    dismiss_subscription: Option<Subscription>,
    /// Held while open, so that a state collected without being closed — this
    /// lives in element state — takes its registration with it.
    deferred_context: Option<DeferredPopover>,
}

impl PopoverState {
    pub fn new(default_open: bool, cx: &mut App) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            tracked_focus_handle: None,
            associated_focus_handle: None,
            previous_focus_handle: None,
            open: default_open,
            on_open_change: None,
            dismiss_subscription: None,
            deferred_context: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.toggle_open(window, cx);
        }
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.toggle_open(window, cx);
        }
    }

    #[doc(hidden)]
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        self.deferred_context = open.then(|| GlobalState::register_deferred_popover(cx));
    }

    #[doc(hidden)]
    pub fn sync_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.transition_to(open, false, window, cx);
    }

    #[doc(hidden)]
    pub fn toggle_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transition_to(!self.open, true, window, cx);
    }

    fn transition_to(
        &mut self,
        opening: bool,
        announce: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open == opening {
            return;
        }
        if opening {
            self.previous_focus_handle = window.focused(cx);
        }
        self.set_open(opening, cx);

        if self.open {
            // Weak: the subscription is stored on this state, so a strong
            // handle would keep the state, and its deferred-popover
            // registration, alive after its trigger is gone.
            let state = cx.entity().downgrade();
            self.tracked_focus_handle
                .clone()
                .unwrap_or_else(|| self.focus_handle.clone())
                .focus(window, cx);

            self.dismiss_subscription =
                Some(
                    window.subscribe(&cx.entity(), cx, move |_, _: &DismissEvent, window, cx| {
                        _ = state.update(cx, |state, cx| state.dismiss(window, cx));
                        window.refresh();
                    }),
                );
        } else {
            self.dismiss_subscription = None;
            if let Some(previous) = self.previous_focus_handle.take() {
                if self.focus_handle.contains_focused(window, cx)
                    || self.associated_focus_handle.as_ref().is_some_and(|focus| focus.contains_focused(window, cx))
                {
                    previous.focus(window, cx);
                }
            }
        }

        if announce && let Some(callback) = self.on_open_change.as_ref() {
            callback(&opening, window, cx);
        }
        cx.notify();
    }

    #[doc(hidden)]
    pub fn track_focus(&mut self, focus_handle: Option<FocusHandle>) {
        self.tracked_focus_handle = focus_handle;
    }

    #[doc(hidden)]
    pub fn set_on_open_change(&mut self, handler: Option<OpenChangeHandler>) {
        self.on_open_change = handler;
    }

    #[doc(hidden)]
    pub fn on_action_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(window, cx);
    }
}

impl Focusable for PopoverState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PopoverState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl EventEmitter<DismissEvent> for PopoverState {}

type TriggerBuilder = Box<dyn FnOnce(bool, &Window, &App) -> AnyElement>;
type ContentBuilder =
    Box<dyn FnOnce(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> AnyElement>;

/// An unstyled popover owning trigger interaction, open state, dismissal, and focus.
///
/// Enter and Space on the trigger toggle the popover. Inside its content, those
/// keys belong to the focused control instead; Escape dismisses the popover and
/// restores the previous focus.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    style: StyleRefinement,
    anchor: Anchor,
    offset: gpui::Pixels,
    horizontal_offset: gpui::Pixels,
    positioning_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    match_trigger_width: bool,
    constrain_height: bool,
    notice_obstruction: bool,
    minimum_chrome_height: gpui::Pixels,
    fallback_active: Option<Rc<Cell<bool>>>,
    on_position: Option<Box<dyn Fn(ResolvedPosition, gpui::Bounds<gpui::Pixels>)>>,
    default_open: bool,
    open: Option<bool>,
    tracked_focus_handle: Option<FocusHandle>,
    associated_focus_handle: Option<FocusHandle>,
    trigger: Option<TriggerBuilder>,
    content: Option<ContentBuilder>,
    mouse_button: MouseButton,
    toggle_on_click: bool,
    overlay_closable: bool,
    outside_interaction: Option<Box<dyn Fn(&gpui::MouseDownEvent, &Window, &App) -> bool>>,
    open_guard: Option<OpenGuard>,
    open_fallback: Option<OpenFallback>,
    on_open_change: Option<OpenChangeHandler>,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            style: StyleRefinement::default(),
            anchor: Anchor::TopLeft,
            offset: gpui::px(0.),
            horizontal_offset: gpui::px(0.),
            positioning_bounds: None,
            match_trigger_width: false,
            constrain_height: false,
            notice_obstruction: false,
            minimum_chrome_height: gpui::px(0.),
            fallback_active: None,
            on_position: None,
            default_open: false,
            open: None,
            tracked_focus_handle: None,
            associated_focus_handle: None,
            trigger: None,
            content: None,
            mouse_button: MouseButton::Left,
            toggle_on_click: false,
            overlay_closable: true,
            outside_interaction: None,
            open_guard: None,
            open_fallback: None,
            on_open_change: None,
        }
    }

    pub fn anchor(mut self, anchor: impl Into<Anchor>) -> Self {
        self.anchor = anchor.into();
        self
    }

    /// Gap from the trigger along the anchor's outward direction, zero by default.
    pub fn offset(mut self, offset: gpui::Pixels) -> Self {
        self.offset = offset;
        self
    }

    /// Moves the horizontal anchor before the popup is clamped to the window.
    pub fn horizontal_offset(mut self, offset: gpui::Pixels) -> Self {
        self.horizontal_offset = offset;
        self
    }

    /// Positions the disclosure against another surface without changing its trigger.
    pub fn positioning_bounds(mut self, bounds: gpui::Bounds<gpui::Pixels>) -> Self {
        self.positioning_bounds = Some(bounds);
        self
    }

    pub fn match_trigger_width(mut self, enabled: bool) -> Self {
        self.match_trigger_width = enabled;
        self
    }

    /// Let the notice shelf avoid this independently anchored popover.
    pub fn notice_obstruction(mut self) -> Self {
        self.notice_obstruction = true;
        self
    }

    pub fn constrain_height(mut self, enabled: bool) -> Self {
        self.constrain_height = enabled;
        self
    }

    pub fn minimum_chrome_height(mut self, height: gpui::Pixels) -> Self {
        self.minimum_chrome_height = height;
        self
    }

    pub fn fallback_active(mut self, active: Rc<Cell<bool>>) -> Self {
        self.fallback_active = Some(active);
        self
    }

    /// Observe geometry to supply presentation such as a pointer arrow.
    pub fn on_position(
        mut self,
        callback: impl Fn(ResolvedPosition, gpui::Bounds<gpui::Pixels>) + 'static,
    ) -> Self {
        self.on_position = Some(Box::new(callback));
        self
    }

    pub fn mouse_button(mut self, mouse_button: MouseButton) -> Self {
        self.mouse_button = mouse_button;
        self
    }

    pub fn toggle_on_click(mut self) -> Self {
        self.toggle_on_click = true;
        self
    }

    pub fn trigger<T>(mut self, trigger: T) -> Self
    where
        T: Selectable + IntoElement + 'static,
    {
        self.trigger = Some(Box::new(|is_open, _, _| {
            let open = trigger.is_open();
            trigger.open(open || is_open).into_any_element()
        }));
        self
    }

    /// Supplies a trigger builder for higher-level presentation facades.
    #[doc(hidden)]
    pub fn trigger_with(
        mut self,
        trigger: impl FnOnce(bool, &Window, &App) -> AnyElement + 'static,
    ) -> Self {
        self.trigger = Some(Box::new(trigger));
        self
    }

    /// Recheck the owning surface before a trigger opens and takes focus.
    pub fn open_guard(mut self, guard: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.open_guard = Some(Rc::new(guard));
        self
    }

    /// Close an anchored surface that no longer fits and use the owned fallback on the next guarded activation.
    pub fn open_fallback(mut self, fallback: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.open_fallback = Some(Rc::new(fallback));
        self
    }

    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.tracked_focus_handle = Some(handle.clone());
        self
    }

    /// Includes an associated surface when restoring focus on dismissal.
    pub fn associated_focus(mut self, handle: &FocusHandle) -> Self {
        self.associated_focus_handle = Some(handle.clone());
        self
    }

    pub fn overlay_closable(mut self, closable: bool) -> Self {
        self.overlay_closable = closable;
        self
    }

    /// Keeps the popover open for an interaction belonging to an associated surface.
    pub fn outside_interaction(
        mut self,
        contains: impl Fn(&gpui::MouseDownEvent, &Window, &App) -> bool + 'static,
    ) -> Self {
        self.outside_interaction = Some(Box::new(contains));
        self
    }

    pub fn on_open_change(
        mut self,
        callback: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(callback));
        self
    }

    pub fn content<F, E>(mut self, content: F) -> Self
    where
        E: IntoElement,
        F: FnOnce(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> E + 'static,
    {
        self.content = Some(Box::new(move |state, window, cx| {
            content(state, window, cx).into_any_element()
        }));
        self
    }
}

/// Styles the trigger container: the element that takes part in the parent
/// layout and whose bounds the popup is anchored to.
impl Styled for Popover {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            PopoverState::new(self.default_open, cx)
        });
        state.update(cx, |state, cx| {
            state.track_focus(self.tracked_focus_handle);
            state.associated_focus_handle = self.associated_focus_handle;
            state.set_on_open_change(self.on_open_change);
            if self.open_fallback.is_some() {
                state.sync_open(false, window, cx);
            } else if let Some(open) = self.open {
                state.sync_open(open, window, cx);
            }
        });

        let open = state.read(cx).is_open();
        let focus_handle = state.read(cx).focus_handle(cx);
        let Some(trigger) = self.trigger else {
            return div().id("empty").into_any_element();
        };
        let parent_view_id = window.current_view();
        let toggle = {
            let state = state.clone();
            let guard = self.open_guard.clone();
            let fallback = self.open_fallback.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                if state.read(cx).is_open() == open
                    && (open || guard.as_ref().is_none_or(|guard| guard(window, cx)))
                {
                    if !open && let Some(fallback) = &fallback {
                        fallback(window, cx);
                        return;
                    }
                    state.update(cx, |state, cx| state.toggle_open(window, cx));
                    cx.notify(parent_view_id);
                }
            })
        };
        let popup = Popup::new(self.id, trigger(open, window, cx))
            .refine_style(&self.style)
            .anchor(self.anchor)
            .offset(self.offset)
            .horizontal_offset(self.horizontal_offset)
            .when_some(self.positioning_bounds, Popup::positioning_bounds)
            .match_trigger_width(self.match_trigger_width)
            .constrain_height(self.constrain_height)
            .when(self.notice_obstruction, Popup::notice_obstruction)
            .when(open, |popup| {
                let state = state.downgrade();
                popup.on_anchor_hidden(move |window, cx| {
                    if let Some(state) = state.upgrade() {
                        state.update(cx, |state, cx| state.dismiss(window, cx));
                        cx.notify(parent_view_id);
                    }
                })
            })
            .minimum_chrome_height(self.minimum_chrome_height)
            .when_some(self.fallback_active, |this, active| {
                this.fallback_active(active)
            })
            .when_some(self.on_position, |this, callback| {
                this.on_position(callback)
            })
            .key_context(CONTEXT)
            .on_action({
                let state = state.clone();
                let guard = self.open_guard.clone();
                let fallback = self.open_fallback.clone();
                move |_: &Confirm, window, cx| {
                    if !state.read(cx).is_open() {
                        if guard.as_ref().is_some_and(|guard| !guard(window, cx)) {
                            return;
                        }
                        if let Some(fallback) = &fallback {
                            fallback(window, cx);
                            return;
                        }
                    }
                    state.update(cx, |state, cx| state.toggle_open(window, cx));
                    cx.notify(parent_view_id);
                }
            })
            .when(self.toggle_on_click, |popup| {
                let toggle = toggle.clone();
                popup.on_click(move |_, window, cx| toggle(window, cx))
            })
            .when(!self.toggle_on_click, |popup| {
                popup.on_mouse_down(self.mouse_button, move |_, window, cx| toggle(window, cx))
            });
        if !open {
            return popup.into_any_element();
        }

        let content = div()
            .id("content")
            // A popover surface is a non-modal dialog: it takes focus and is
            // dismissed with Escape, which is what this role tells assistive
            // technology to expect.
            .role(Role::Dialog)
            .when(self.match_trigger_width, |this| this.w_full().min_w_0())
            .when(self.constrain_height, |this| {
                this.flex().flex_col().min_h_0()
            })
            .occlude()
            .tab_group()
            .track_focus(&focus_handle)
            .key_context(CONTENT_CONTEXT)
            .on_action(window.listener_for(&state, PopoverState::on_action_cancel))
            .when_some(self.content, |this, content| {
                this.child(state.update(cx, |state, cx| (content)(state, window, cx)))
            })
            .when(self.overlay_closable, |this| {
                this.on_mouse_down_out({
                    let state = state.clone();
                    let outside_interaction = self.outside_interaction;
                    move |event, window, cx| {
                        if outside_interaction.as_ref().is_some_and(|contains| contains(event, window, cx)) {
                            return;
                        }
                        state.update(cx, |state, cx| state.dismiss(window, cx));
                        cx.notify(parent_view_id);
                    }
                })
            });
        popup.content(content).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, Render, point, px};
    use std::{cell::RefCell, rc::Rc};

    /// Popover state lives in element state, which is collected as soon as it
    /// stops being rendered — a trigger scrolled out of a virtual list, a panel
    /// closed with its menu open. A registration that outlived it would leave
    /// the application believing a popup is open for the rest of the session.
    #[gpui::test]
    fn a_state_dropped_while_open_closes_the_deferred_context(cx: &mut gpui::TestAppContext) {
        let state = cx.update(|cx| {
            GlobalState::init(cx);
            let state = cx.new(|cx| PopoverState::new(false, cx));
            state.update(cx, |state, cx| state.set_open(true, cx));
            assert!(GlobalState::is_in_deferred_context(cx));
            state
        });

        cx.update(|_| drop(state));
        cx.update(|cx| assert!(!GlobalState::is_in_deferred_context(cx)));
    }

    #[gpui::test]
    fn open_state_registers_and_unregisters_deferred_context(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            GlobalState::init(cx);
            let state = cx.new(|cx| PopoverState::new(false, cx));

            state.update(cx, |state, cx| state.set_open(true, cx));
            assert!(state.read(cx).is_open());
            assert!(GlobalState::is_in_deferred_context(cx));

            state.update(cx, |state, cx| state.set_open(false, cx));
            assert!(!state.read(cx).is_open());
            assert!(!GlobalState::is_in_deferred_context(cx));
        });
    }

    struct PopoverHarness {
        changes: Rc<RefCell<Vec<bool>>>,
        default_open: bool,
    }

    struct KeyboardPopoverHarness {
        trigger_focus: FocusHandle,
    }

    impl Render for KeyboardPopoverHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Popover::new("keyboard-popover")
                .trigger(
                    crate::Button::new("keyboard-trigger")
                        .track_focus(&self.trigger_focus)
                        .child("Open"),
                )
                .content(|_, _, _| {
                    div()
                        .debug_selector(|| "keyboard-popover-content".into())
                        .size(px(40.))
                })
        }
    }

    struct ResizingPopoverHarness {
        trigger_focus: FocusHandle,
        fallback_calls: Rc<Cell<usize>>,
    }

    impl Render for ResizingPopoverHarness {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let fallback_calls = self.fallback_calls.clone();
            Popover::new("resizing-popover")
                .trigger(
                    crate::Button::new("resizing-trigger")
                        .track_focus(&self.trigger_focus)
                        .child("Details"),
                )
                .when(window.viewport_size().width < px(600.), |popover| {
                    popover.open_fallback(move |_, _| fallback_calls.set(fallback_calls.get() + 1))
                })
                .content(|_, _, _| {
                    div()
                        .debug_selector(|| "resizing-popover-content".into())
                        .size(px(40.))
                })
        }
    }

    #[gpui::test]
    fn losing_the_placement_band_closes_and_restores_the_trigger(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let fallback_calls = Rc::new(Cell::new(0));
        let (view, window) = cx.add_window_view({
            let fallback_calls = fallback_calls.clone();
            move |_, cx| ResizingPopoverHarness {
                trigger_focus: cx.focus_handle(),
                fallback_calls,
            }
        });
        window.simulate_resize(gpui::size(px(800.), px(600.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            view.read(cx).trigger_focus.clone().focus(window, cx);
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("resizing-popover-content").is_some());

        window.simulate_resize(gpui::size(px(500.), px(600.)));
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(view.read(cx).trigger_focus.is_focused(window));
        });
        assert!(window.debug_bounds("resizing-popover-content").is_none());
        assert_eq!(fallback_calls.get(), 0, "resizing must not open the dialog");
        window.simulate_keystrokes("enter");
        assert_eq!(fallback_calls.get(), 1, "only activation opens the fallback");
    }

    impl Render for PopoverHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let changes = self.changes.clone();
            Popover::new("base-popover")
                .default_open(self.default_open)
                .trigger_with(|_, _, _| div().child("Open").into_any_element())
                .content(|_, _, _| {
                    div()
                        .debug_selector(|| "base-popover-content".into())
                        .size(px(40.))
                })
                .on_open_change(move |open, _, _| changes.borrow_mut().push(*open))
        }
    }

    #[gpui::test]
    fn unstyled_popover_owns_pointer_open_and_outside_dismiss(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let changes = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let changes = changes.clone();
            move |_, _| PopoverHarness {
                changes,
                default_open: false,
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("base-popover-content").is_some());

        cx.simulate_click(point(px(300.), px(300.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("base-popover-content").is_none());
        assert_eq!(&*changes.borrow(), &[true, false]);
    }

    struct AssociatedSurfaceHarness {
        hitbox: Rc<RefCell<Option<gpui::Hitbox>>>,
        clicks: Rc<Cell<usize>>,
    }

    impl Render for AssociatedSurfaceHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let hitbox = self.hitbox.clone();
            let surface_hitbox = self.hitbox.clone();
            let clicks = self.clicks.clone();
            div()
                .size(px(400.))
                .child(
                    Popover::new("associated-popover")
                        .default_open(true)
                        .trigger_with(|_, _, _| div().child("Open").into_any_element())
                        .outside_interaction(move |event, window, _| {
                            hitbox.borrow().as_ref().is_some_and(|hitbox| {
                                hitbox.is_hovered_at(event.position, window)
                            })
                        })
                        .content(|_, _, _| {
                            div().debug_selector(|| "associated-content".into()).size(px(40.))
                        }),
                )
                .child(
                    div().id("associated-surface").absolute().top(px(150.)).left(px(150.))
                        .size(px(50.))
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                        .child(gpui::canvas(
                            move |bounds, window, _| {
                                *surface_hitbox.borrow_mut() = Some(window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal));
                            },
                            |_, _, _, _| {},
                        ).size_full()),
                )
        }
    }

    #[gpui::test]
    fn associated_surface_accepts_clicks_but_other_outside_clicks_dismiss(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let clicks = Rc::new(Cell::new(0));
        let (_, window) = cx.add_window_view({
            let clicks = clicks.clone();
            move |_, _| AssociatedSurfaceHarness { hitbox: Rc::default(), clicks }
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_click(point(px(175.), px(175.)), Default::default());
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(clicks.get(), 1);
        assert!(window.debug_bounds("associated-content").is_some());
        window.simulate_click(point(px(300.), px(300.)), Default::default());
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("associated-content").is_none());
    }

    #[gpui::test]
    fn default_open_renders_content_without_activation(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (_, cx) = cx.add_window_view(|_, _| PopoverHarness {
            changes: Rc::new(RefCell::new(Vec::new())),
            default_open: true,
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("base-popover-content").is_some());
    }

    /// A trigger that keeps "open" and "selected" apart, the way a downstream
    /// sidebar row does: it is selected when it is the current view, and open
    /// only while its popover is showing.
    #[derive(IntoElement)]
    struct RecordingTrigger {
        calls: Rc<RefCell<Vec<(&'static str, bool)>>>,
        selected: bool,
        open: bool,
    }

    impl Selectable for RecordingTrigger {
        fn selected(mut self, selected: bool) -> Self {
            self.calls.borrow_mut().push(("selected", selected));
            self.selected = selected;
            self
        }

        fn is_selected(&self) -> bool {
            self.selected
        }

        fn open(mut self, open: bool) -> Self {
            self.calls.borrow_mut().push(("open", open));
            self.open = open;
            self
        }

        fn is_open(&self) -> bool {
            self.open
        }
    }

    impl RenderOnce for RecordingTrigger {
        fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
            div().size(px(40.)).child("Open")
        }
    }

    struct RecordingTriggerHarness {
        calls: Rc<RefCell<Vec<(&'static str, bool)>>>,
    }

    impl Render for RecordingTriggerHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Popover::new("recording-popover")
                .trigger(RecordingTrigger {
                    calls: self.calls.clone(),
                    selected: false,
                    open: false,
                })
                .content(|_, _, _| div().size(px(40.)))
        }
    }

    #[gpui::test]
    fn an_open_popover_tells_its_trigger_it_is_open_not_selected(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let calls = calls.clone();
            move |_, _| RecordingTriggerHarness { calls }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        calls.borrow_mut().clear();

        cx.simulate_click(point(px(20.), px(10.)), Default::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let calls = calls.borrow();
        assert!(
            calls.contains(&("open", true)),
            "an open popover marks its trigger open, got {calls:?}"
        );
        assert!(
            !calls.iter().any(|(name, _)| *name == "selected"),
            "opening must not touch the trigger's own selection, got {calls:?}"
        );
    }

    #[gpui::test]
    fn keyboard_activation_opens_the_popover(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (view, cx) = cx.add_window_view(|_, cx| KeyboardPopoverHarness {
            trigger_focus: cx.focus_handle(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.update(|window, cx| {
            let focus = view.read(cx).trigger_focus.clone();
            focus.focus(window, cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.draw(cx).clear(cx));

        assert!(cx.debug_bounds("keyboard-popover-content").is_some());
    }
}
