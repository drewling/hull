use crate::components::focus_reveal_region;
use crate::content_region::ContentRegion;
use gpui::Focusable as _;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, AnyWindowHandle, App, AppContext as _,
    ClickEvent, Context, ElementId, Entity, EntityId, FocusHandle, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{ActiveTheme as _, Colorize as _, button::Button};
use gpui_kit::base::{
    Root, RootPlugin, Toast, ToastManager, ToastMotion, ToastOptions, ToastStack, ToastStackState,
    ToastTransitionStatus,
};
use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};

const WIDE_TOAST_WIDTH: f32 = 440.0;
const TOAST_TOP_GAP: f32 = 12.0;
pub(crate) const COMPACT_SHELF_MAX_HEIGHT: f32 = 480.0;

pub(crate) fn compact_shelf_viewport_height(window: &Window, cx: &App) -> Option<gpui::Pixels> {
    let height = ContentRegion::bounds(window, cx)?.size.height;
    (height <= px(COMPACT_SHELF_MAX_HEIGHT)).then_some(height)
}

fn toast_motion(cx: &App) -> ToastMotion {
    let motion = cx.theme().motion_tokens();
    ToastMotion {
        duration: motion.duration_normal,
        exit_duration: motion.duration_fast,
        ..ToastMotion::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    Unique(EntityId),
    Typed(TypeId, Option<ElementId>),
}

const TOAST_MIN_HEIGHT: f32 = 48.;
const TOAST_MAX_HEIGHT: f32 = 56.;
const TOAST_RADIUS: f32 = 24.;

type Builder<T> = Rc<dyn Fn(&mut Window, &mut Context<Notice>) -> T>;

/// One failure a view is showing. A newer failure is a new identity, so an older toast's
/// Dismiss and Retry find nothing to act on.
#[derive(Default)]
pub(crate) struct Failure<T = ()>(Rc<(T, Cell<bool>)>);

impl<T> Failure<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(Rc::new((value, Cell::new(false))))
    }

    pub(crate) fn dismissed(&self) -> bool {
        self.0.1.get()
    }

    fn dismiss(&self) {
        self.0.1.set(true);
    }

    /// The same failure under a new identity, which makes toasts already showing it inert.
    pub(crate) fn renewed(&self) -> Self
    where
        T: Clone,
    {
        Self(Rc::new((self.0.0.clone(), self.0.1.clone())))
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Failure<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.0.fmt(formatter)
    }
}

impl<T> Clone for Failure<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Failure<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Eq for Failure<T> {}

impl<T> std::ops::Deref for Failure<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0.0
    }
}

type RetryRun<V> = dyn Fn(&mut V, &ClickEvent, &mut Window, &mut Context<V>);

/// The Retry button of an error toast and what it does.
pub(crate) struct Retry<V> {
    button: Rc<dyn Fn() -> Button>,
    run: Rc<RetryRun<V>>,
}

impl<V> Retry<V> {
    pub(crate) fn new(
        button: impl Fn() -> Button + 'static,
        run: impl Fn(&mut V, &ClickEvent, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        Self {
            button: Rc::new(button),
            run: Rc::new(run),
        }
    }
}

/// Replaces the toast under `notice`'s key with one for `failure`, or only removes it when
/// there is none or it was dismissed. Dismiss and Retry act only while `current` still
/// returns that same failure.
pub(crate) fn sync_error_toast<V: 'static, T: 'static>(
    window: &Window,
    cx: &mut Context<V>,
    mut notice: Notice,
    failure: Option<Failure<T>>,
    current: fn(&V, &App) -> Option<Failure<T>>,
    retry: Option<Retry<V>>,
) {
    if let Some(key) = notice.key.clone() {
        remove(window, key, cx);
    }
    let Some(failure) = failure.filter(|failure| !failure.dismissed()) else {
        return;
    };
    let view = cx.weak_entity();
    if let Some(Retry { button, run }) = retry {
        let (view, failure) = (view.clone(), failure.clone());
        notice = notice.action(move |_, _| {
            let (view, failure, run) = (view.clone(), failure.clone(), run.clone());
            button().on_click(move |event, window, cx| {
                // The view can close before the toast is used.
                drop(view.update(cx, |view, cx| {
                    if current(view, cx).as_ref() == Some(&failure) && !failure.dismissed() {
                        run(view, event, window, cx);
                    }
                }));
            })
        });
    }
    let notice = notice.on_dismiss(move |_, cx| {
        // The view can close before the toast is dismissed.
        drop(view.update(cx, |view, cx| {
            if current(view, cx).as_ref() == Some(&failure) {
                failure.dismiss();
                cx.notify();
            }
        }));
    });
    window.push_toast(notice, cx);
}

/// Syncs a view's toast after the current update, when its window can be borrowed.
pub(crate) fn defer_toast<V: 'static>(
    window: AnyWindowHandle,
    cx: &mut Context<V>,
    sync: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let view = cx.weak_entity();
    cx.defer(move |cx| {
        // The window or view may close before the deferred update.
        drop(window.update(cx, |_, window, cx| {
            drop(view.update(cx, |view, cx| sync(view, window, cx)));
        }));
    });
}
type FullMessageCallback = Rc<dyn Fn(&mut Window, &mut App)>;

type PillBounds = Cell<Option<gpui::Bounds<gpui::Pixels>>>;

fn full_message_is_visible(
    visible: gpui::Bounds<gpui::Pixels>,
    bounds: gpui::Bounds<gpui::Pixels>,
    lines: usize,
    text_matches: bool,
    allow_wrapping: bool,
) -> bool {
    visible == bounds
        && bounds.size.width > px(0.)
        && bounds.size.height > px(0.)
        && (allow_wrapping || lines <= 1)
        && text_matches
}

#[derive(Clone)]
pub(crate) struct ToastScope {
    pill: Rc<RefCell<std::rc::Weak<PillBounds>>>,
    focus: FocusHandle,
    popover: Rc<RefCell<Option<gpui::WeakEntity<gpui_kit::base::PopoverState>>>>,
}

impl ToastScope {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            popover: Rc::default(),
            pill: Rc::default(),
        }
    }

    pub(crate) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(crate) fn popover_content(&self, cx: &Context<gpui_kit::base::PopoverState>) -> gpui::Div {
        *self.popover.borrow_mut() = Some(cx.weak_entity());
        let pill = self.pill.clone();
        div().on_mouse_down_out(cx.listener(
            move |state, event: &gpui::MouseDownEvent, window, cx| {
                if !pill
                    .borrow()
                    .upgrade()
                    .and_then(|bounds| bounds.get())
                    .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    state.dismiss(window, cx);
                }
            },
        ))
    }
}

#[derive(Default)]
pub(crate) struct Notice {
    key: Option<Key>,
    error: bool,
    message: Option<SharedString>,
    show_full_message: bool,
    on_full_message: Option<FullMessageCallback>,
    content: Option<Builder<AnyElement>>,
    action: Option<Builder<Button>>,
    pill_bounds: Rc<PillBounds>,
    dismiss_id: Option<&'static str>,
    on_dismiss: Option<Builder<()>>,
    standalone: bool,
    sticky: bool,
    action_focus: Option<FocusHandle>,
    action_was_focused: Rc<Cell<bool>>,
    status: Option<ToastTransitionStatus>,
    front: bool,
    scope: Option<ToastScope>,
}

impl Notice {
    pub(crate) fn scoped(mut self, scope: ToastScope) -> Self {
        *scope.pill.borrow_mut() = Rc::downgrade(&self.pill_bounds);
        self.scope = Some(scope);
        self
    }

    pub(crate) fn error() -> Self {
        Self {
            error: true,
            ..Self::default()
        }
    }

    pub(crate) fn id<T: 'static>(mut self) -> Self {
        self.key = Some(Key::Typed(TypeId::of::<T>(), None));
        self
    }

    pub(crate) fn id1<T: 'static>(mut self, id: impl Into<ElementId>) -> Self {
        self.key = Some(Key::Typed(TypeId::of::<T>(), Some(id.into())));
        self
    }

    pub(crate) fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Lets the message use as many wrapped lines as it needs. The normal toast
    /// presentation remains deliberately compact.
    pub(crate) fn show_full_message(mut self) -> Self {
        self.show_full_message = true;
        self
    }

    pub(crate) fn on_full_message(
        mut self,
        callback: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_full_message = Some(Rc::new(callback));
        self
    }

    pub(crate) fn content(mut self, build: impl Fn() -> AnyElement + 'static) -> Self {
        self.content = Some(Rc::new(move |_, _| build()));
        self
    }

    pub(crate) fn action(
        mut self,
        build: impl Fn(&mut Window, &mut Context<Self>) -> Button + 'static,
    ) -> Self {
        self.action = Some(Rc::new(build));
        self
    }

    pub(crate) fn with_dismiss(mut self, id: &'static str) -> Self {
        self.dismiss_id = Some(id);
        self
    }

    /// Stays until it is dismissed or removed, for a failure the user still has to act on.
    pub(crate) fn sticky(mut self) -> Self {
        self.sticky = true;
        self
    }

    pub(crate) fn standalone(mut self) -> Self {
        self.standalone = true;
        self
    }

    pub(crate) fn on_dismiss(
        mut self,
        callback: impl Fn(&mut Window, &mut Context<Self>) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Rc::new(callback));
        self
    }

    pub(crate) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.standalone {
            self.status = Some(ToastTransitionStatus::Ending);
            cx.notify();
            return;
        }
        let id = cx.entity_id();
        let key = self.key.clone().unwrap_or(Key::Unique(id));
        if let Some(layer) = ToastLayer::get(window, cx) {
            let dismissed = layer.update(cx, |layer, cx| {
                let lane = &mut layer.top;
                let dismissed = lane
                    .notices
                    .get(&key)
                    .is_some_and(|notice| notice.entity_id() == id)
                    && lane.notices.dismiss(&key, cx.background_executor().now());
                if dismissed {
                    layer.start_timer(window, cx);
                }
                dismissed
            });
            if dismissed {
                if self.scope.is_none()
                    && ToastLayer::flow_host(window, cx)
                    && self
                        .action_focus
                        .as_ref()
                        .is_some_and(|focus| focus.contains_focused(window, cx))
                {
                    window.focus_next(cx);
                }
                self.status = Some(ToastTransitionStatus::Ending);
                cx.notify();
                cx.refresh_windows();
            }
        }
    }
}

impl Render for Notice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let entity_id = cx.entity_id();
        let action = self.action.as_ref().map(|build| {
            build(window, cx)
                .h(px(crate::theme::CONTROL_HEIGHT))
                .text_size(px(META_SIZE))
                .flex_shrink_0()
        });
        let pill_bounds = self.pill_bounds.clone();
        let dismiss = self.dismiss_id.map(|id| {
            crate::components::action_button(
                id,
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Default,
            )
            .label("Dismiss")
            .text_size(px(META_SIZE))
            .flex_shrink_0()
            .on_click(cx.listener(|notice, _, window, cx| {
                let was_ending = notice.status == Some(ToastTransitionStatus::Ending);
                notice.dismiss(window, cx);
                if !was_ending
                    && notice.status == Some(ToastTransitionStatus::Ending)
                    && let Some(callback) = notice.on_dismiss.clone()
                {
                    callback(window, cx);
                }
            }))
        });
        let has_actions = action.is_some() || dismiss.is_some();
        let content = self.content.as_ref().map(|build| build(window, cx));
        let mut card = Toast::new("hull-toast");
        if let Some(message) = &self.message {
            card = card.aria_label(message.clone());
        }
        if let Some(status) = self.status {
            card = card.transition_status(status);
        }
        let closing = self.status == Some(ToastTransitionStatus::Ending);
        let layer = ToastLayer::get(window, cx);
        let motion = layer
            .as_ref()
            .map_or_else(|| toast_motion(cx), |layer| layer.read(cx).top.motion);
        let tokens = cx.theme().motion_tokens();
        let (duration, easing) = if closing {
            (motion.exit_duration, tokens.easing_exit.clone())
        } else {
            (motion.duration, tokens.easing_enter.clone())
        };
        let fade = Animation::new(duration).with_easing(move |t| easing.sample(t));
        let in_flow = ToastLayer::flow_host(window, cx);
        let actions = has_actions.then(|| {
            let buttons = gpui_component::h_flex()
                .flex_shrink_0()
                .gap(px(spacing::XS))
                .children(action)
                .children(dismiss);
            let Some(layer) = layer.filter(|_| in_flow && !self.standalone) else {
                return buttons.into_any_element();
            };
            let scroll = layer.read(cx).top.flow_scroll.clone();
            let focus = self
                .action_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            focus_reveal_region(scroll, &focus, &self.action_was_focused)
                .child(buttons)
                .into_any_element()
        });
        // The glass is the pill's only edge, so an error says so in its tint.
        let tint: gpui::Hsla = theme.bg.into();
        let tint = if self.error {
            tint.mix_oklab(theme.status_error.into(), 0.85)
        } else {
            tint
        };
        let measured_message = self.message.clone().map(|message| {
            let text = gpui::StyledText::new(message.clone());
            let layout = text.layout().clone();
            let show_full_message = self.show_full_message;
            let callback = (self.status == Some(ToastTransitionStatus::Present)
                && (self.front || in_flow))
                .then(|| self.on_full_message.clone())
                .flatten();
            let witness = callback.map(|callback| {
                gpui::canvas(
                    move |_, window, cx| {
                        let bounds = layout.bounds();
                        let visible = bounds.intersect(&window.content_mask().bounds);
                        let lines: usize = layout
                            .line_layouts()
                            .iter()
                            .map(|line| 1 + line.wrap_boundaries.len())
                            .sum();
                        if full_message_is_visible(
                            visible,
                            bounds,
                            lines,
                            layout.text() == message.as_ref(),
                            show_full_message,
                        ) {
                            callback(window, cx);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
            });
            (text, witness)
        });
        #[cfg(target_os = "macos")]
        let glass_id =
            (self.front || in_flow).then(|| format!("hull-toast-glass-{:?}", cx.entity_id()));
        div()
            .debug_selector(|| "hull-toast-content".to_owned())
            .w_full()
            .flex()
            .justify_center()
            .child(
                card.debug_selector(|| "hull-toast-pill".to_owned())
                    .flex()
                    .items_center()
                    .max_w_full()
                    .min_h(px(TOAST_MIN_HEIGHT))
                    .py(px(10.))
                    .relative()
                    .when_some(self.scope.clone(), |card, scope| {
                        let popover = scope.popover.clone();
                        card.track_focus(&scope.focus)
                            .key_context("PopoverContent")
                            .on_action(move |_: &gpui_kit::base::actions::Cancel, window, cx| {
                                if let Some(popover) =
                                    popover.borrow().as_ref().and_then(|weak| weak.upgrade())
                                {
                                    // The toast sits outside the popover's focus tree; hand focus
                                    // back so dismissing restores the trigger.
                                    let inside = popover.read(cx).focus_handle(cx);
                                    inside.focus(window, cx);
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                }
                            })
                    })
                    .when(in_flow, |card| card.block_mouse_except_scroll())
                    .when(!in_flow, |card| card.occlude())
                    .pl(px(20.))
                    .pr(px(if has_actions { 10. } else { 20. }))
                    .gap(px(12.))
                    .rounded(px(TOAST_RADIUS))
                    .bg(tint)
                    .font_family("Inter")
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .line_height(px(18.))
                    .text_center()
                    .when(true, |card| {
                        #[cfg(target_os = "macos")]
                        let card = card.map(|card| match glass_id {
                            // Only the shared glass cutout may expose pixels behind the pill.
                            Some(id) => card.child(crate::composer_pill::control_glass::underlay(
                                id,
                                TOAST_RADIUS,
                                tint,
                                false,
                                0.,
                            )),
                            // A toast behind the front one has no glass, so it keeps a border.
                            None => card.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(px(TOAST_RADIUS))
                                    .border_1()
                                    .border_color(theme.border),
                            ),
                        });
                        card
                    })
                    .child(
                        div()
                            .debug_selector(|| "hull-toast-message".to_owned())
                            .min_w_0()
                            .whitespace_normal()
                            .when(!self.show_full_message, |message| {
                                message.max_h(px(18.)).line_clamp(1).text_ellipsis()
                            })
                            .children(measured_message.map(|(text, witness)| {
                                div().relative().child(text).children(witness)
                            }))
                            .children(content),
                    )
                    .children(actions)
                    .child(
                        gpui::canvas(
                            move |bounds, _, cx| {
                                if pill_bounds.replace(Some(bounds)) != Some(bounds) {
                                    cx.notify(entity_id);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .with_animation(
                        ElementId::NamedInteger("toast-fade".into(), u64::from(closing)),
                        fade,
                        move |card, delta| card.opacity(if closing { 1. - delta } else { delta }),
                    ),
            )
    }
}

struct Lane {
    notices: ToastManager<Key, Entity<Notice>>,
    motion: ToastMotion,
    stack: ToastStackState,
    focus: FocusHandle,
    flow_focus: FocusHandle,
    flow_scroll: ScrollHandle,
}

impl Lane {
    fn new(cx: &mut App) -> Self {
        let motion = toast_motion(cx);
        Self {
            notices: ToastManager::new(motion),
            motion,
            stack: ToastStackState::default(),
            focus: cx.focus_handle().tab_stop(true),
            flow_focus: cx.focus_handle().tab_stop(true),
            flow_scroll: ScrollHandle::default(),
        }
    }

    fn sync(&self, cx: &mut App) {
        // ToastStack paints the newest mounted item in front, including during its exit.
        let front = self
            .notices
            .iter()
            .next_back()
            .map(|(_, notice, _)| notice.entity_id());
        for (_, notice, status) in self.notices.iter() {
            let is_front = front == Some(notice.entity_id());
            notice.update(cx, |notice, cx| {
                if notice.status != Some(status) || notice.front != is_front {
                    notice.status = Some(status);
                    notice.front = is_front;
                    cx.notify();
                }
            });
        }
    }

    fn advance(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let advance = self.notices.advance(cx.background_executor().now(), false);
        if advance.removed.iter().any(|(_, notice)| {
            notice
                .read(cx)
                .action_focus
                .as_ref()
                .is_some_and(|focus| focus.contains_focused(window, cx))
        }) {
            window.focus_next(cx);
        }
        if advance.changed {
            self.sync(cx);
        }
        advance.changed
    }

    fn render(&self, id: &'static str, anchor: Anchor) -> ToastStack {
        let entries: Vec<_> = self.notices.iter().collect();
        let first = entries
            .iter()
            .filter(|(_, _, status)| *status != ToastTransitionStatus::Ending)
            .count()
            .saturating_sub(10);
        let mut active = 0;
        entries
            .into_iter()
            .filter(|(_, _, status)| {
                if *status == ToastTransitionStatus::Ending {
                    true
                } else {
                    let visible = active >= first;
                    active += 1;
                    visible
                }
            })
            .fold(
                ToastStack::new(id, self.stack.clone())
                    .motion(self.motion)
                    .placement(anchor)
                    .focus_handle(self.focus.clone()),
                |stack, (_, notice, _)| {
                    stack.item(("hull-toast-entry", notice.entity_id()), notice.clone())
                },
            )
    }
}

pub(crate) struct ToastLayer {
    top: Lane,
    advancing: bool,
}

impl RootPlugin for ToastLayer {}

impl ToastLayer {
    pub(crate) fn register(cx: &mut App) {
        Root::register_plugin(cx, |_, cx| Self {
            top: Lane::new(cx),
            advancing: false,
        });
    }

    fn get(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>().flatten()?.read(cx).plugin::<Self>()
    }

    pub(crate) fn flow_host(window: &Window, cx: &App) -> bool {
        window.root::<Root>().flatten().is_some_and(|root| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<crate::shell::AppShell>()
                .is_ok()
        })
    }

    fn start_timer(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.advancing {
            return;
        }
        self.advancing = true;
        cx.spawn_in(window, async move |layer, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let active = layer.update_in(cx, |layer, window, cx| {
                    if layer.top.advance(window, cx) {
                        cx.notify();
                        cx.refresh_windows();
                    }
                    layer.advancing = !layer.top.notices.is_empty();
                    layer.advancing
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Render for ToastLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let viewport = window.viewport_size();
        let width = (viewport.width - px(2. * spacing::LG))
            .max(px(0.))
            .min(px(WIDE_TOAST_WIDTH));
        div().size_full().children(
            (!Self::flow_host(window, cx) && !self.top.notices.is_empty()).then(|| {
                self.top
                    .render("hull-toasts-top", Anchor::TopCenter)
                    .absolute()
                    .w(width)
                    .max_h(viewport.height)
                    .left((viewport.width - width) / 2.)
                    .top(
                        gpui_component::notification::NotificationSettings::default()
                            .margins
                            .top
                            + px(spacing::XXS),
                    )
            }),
        )
    }
}

pub(crate) trait ToastWindowExt {
    fn toast_shelf_bounds(&self, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>>;

    fn has_toast<T: 'static>(&self, cx: &App) -> bool;
    fn has_toast1<T: 'static>(&self, key: impl Into<ElementId>, cx: &App) -> bool;
    fn push_toast(&self, notice: Notice, cx: &mut App);
    fn remove_toast<T: 'static>(&self, cx: &mut App);
    fn remove_toast1<T: 'static>(&self, key: impl Into<ElementId>, cx: &mut App);
}

impl ToastWindowExt for Window {
    fn toast_shelf_bounds(&self, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
        if !ToastLayer::flow_host(self, cx) {
            return None;
        }
        let layer = ToastLayer::get(self, cx)?;
        let layer = layer.read(cx);
        let bounds = layer.top.flow_scroll.bounds();
        (!layer.top.notices.is_empty() && bounds.size.height > px(0.)).then_some(bounds)
    }

    fn has_toast<T: 'static>(&self, cx: &App) -> bool {
        ToastLayer::get(self, cx).is_some_and(|layer| {
            let layer = layer.read(cx);
            let key = Key::Typed(TypeId::of::<T>(), None);
            layer.top.notices.get(&key).is_some()
        })
    }

    fn has_toast1<T: 'static>(&self, key: impl Into<ElementId>, cx: &App) -> bool {
        let key = Key::Typed(TypeId::of::<T>(), Some(key.into()));
        ToastLayer::get(self, cx)
            .is_some_and(|layer| layer.read(cx).top.notices.get(&key).is_some())
    }

    fn push_toast(&self, notice: Notice, cx: &mut App) {
        let Some(layer) = ToastLayer::get(self, cx) else {
            return;
        };
        let key = notice.key.clone();
        let timeout = (!notice.sticky).then_some(Duration::from_secs(8));
        let notice = cx.new(|_| notice);
        let key = key.unwrap_or(Key::Unique(notice.entity_id()));
        layer.update(cx, |layer, cx| {
            let now = cx.background_executor().now();
            let lane = &mut layer.top;
            if !lane.flow_focus.contains_focused(self, cx) {
                lane.flow_scroll.scroll_to_bottom();
            }
            lane.notices
                .push(key, notice, ToastOptions { timeout }, now);
            lane.sync(cx);
            layer.start_timer(self, cx);
            cx.notify();
            cx.refresh_windows();
        });
    }

    fn remove_toast<T: 'static>(&self, cx: &mut App) {
        remove(self, Key::Typed(TypeId::of::<T>(), None), cx);
    }

    fn remove_toast1<T: 'static>(&self, key: impl Into<ElementId>, cx: &mut App) {
        remove(self, Key::Typed(TypeId::of::<T>(), Some(key.into())), cx);
    }
}

mod placement;

fn remove(window: &Window, key: Key, cx: &mut App) {
    if let Some(layer) = ToastLayer::get(window, cx) {
        layer.update(cx, |layer, cx| {
            let now = cx.background_executor().now();
            if layer.top.notices.dismiss(&key, now) {
                layer.top.sync(cx);
                layer.start_timer(window, cx);
            }
            cx.notify();
            cx.refresh_windows();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn full_message_visibility_accepts_a_fully_visible_wrapped_destination() {
        let bounds = gpui::Bounds {
            origin: point(px(12.), px(12.)),
            size: size(px(240.), px(54.)),
        };

        assert!(full_message_is_visible(bounds, bounds, 3, true, true));
        assert!(
            !full_message_is_visible(bounds, bounds, 3, true, false),
            "compact notices remain single-line"
        );
        assert!(
            !full_message_is_visible(
                gpui::Bounds {
                    origin: point(px(12.), px(12.)),
                    size: size(px(240.), px(36.)),
                },
                bounds,
                3,
                true,
                true,
            ),
            "a clipped destination must not acknowledge the install"
        );
    }
}
