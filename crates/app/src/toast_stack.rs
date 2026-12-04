use crate::components::focus_reveal_region;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, ElementId,
    Entity, EntityId, FocusHandle, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::{ActiveTheme as _, button::Button};
use gpui_kit::base::{
    ElementExt as _, Root, RootPlugin, Toast, ToastManager, ToastMotion, ToastOptions, ToastStack,
    ToastStackState, ToastTransitionStatus,
};
use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};

const WIDE_TOAST_WIDTH: f32 = 440.0;
const TOAST_OBSTRUCTION_GAP: f32 = 12.0;
pub(crate) const COMPACT_SHELF_MAX_HEIGHT: f32 = 480.0;

pub(crate) fn compact_shelf_viewport_height(window: &Window, cx: &App) -> Option<gpui::Pixels> {
    let root = window.root::<Root>().flatten()?;
    let height = root.read(cx).content_bounds()?.size.height;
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
type FullMessageCallback = Rc<dyn Fn(&mut Window, &mut App)>;
type SecondaryActionBuilder =
    Rc<dyn Fn(Option<gpui::Bounds<gpui::Pixels>>, &Window, &App) -> AnyElement>;

#[derive(Clone)]
pub(crate) struct ToastScope {
    focus: FocusHandle,
    hitbox: Rc<RefCell<Option<gpui::Hitbox>>>,
    popover: Rc<RefCell<Option<gpui::WeakEntity<gpui_kit::base::PopoverState>>>>,
}

impl ToastScope {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            hitbox: Rc::default(),
            popover: Rc::default(),
        }
    }

    pub(crate) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(crate) fn attach(&self, popover: gpui::WeakEntity<gpui_kit::base::PopoverState>) {
        *self.popover.borrow_mut() = Some(popover);
    }

    pub(crate) fn contains(&self, event: &gpui::MouseDownEvent, window: &Window) -> bool {
        self.hitbox
            .borrow()
            .as_ref()
            .is_some_and(|hitbox| hitbox.is_hovered_at(event.position, window))
    }
}

#[derive(Default)]
pub(crate) struct Notice {
    key: Option<Key>,
    error: bool,
    message: Option<SharedString>,
    on_full_message: Option<FullMessageCallback>,
    content: Option<Builder<AnyElement>>,
    action: Option<Builder<Button>>,
    secondary_action: Option<SecondaryActionBuilder>,
    pill_bounds: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    dismiss_id: Option<&'static str>,
    on_dismiss: Option<Builder<()>>,
    persistent: bool,
    standalone: bool,
    action_focus: Option<FocusHandle>,
    action_was_focused: Rc<Cell<bool>>,
    status: Option<ToastTransitionStatus>,
    front: bool,
    scope: Option<ToastScope>,
}

impl Notice {
    pub(crate) fn scoped(mut self, scope: ToastScope) -> Self {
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

    pub(crate) fn secondary_action(
        mut self,
        build: impl Fn(Option<gpui::Bounds<gpui::Pixels>>, &Window, &App) -> AnyElement + 'static,
    ) -> Self {
        self.secondary_action = Some(Rc::new(build));
        self
    }

    pub(crate) fn with_dismiss(mut self, id: &'static str) -> Self {
        self.dismiss_id = Some(id);
        self
    }

    pub(crate) fn persistent(mut self) -> Self {
        self.persistent = true;
        self
    }

    pub(crate) fn standalone(mut self) -> Self {
        self.standalone = true;
        self.persistent = true;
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
        let key = self.key.clone().unwrap_or(Key::Unique(entity_id));
        let action = self.action.as_ref().map(|build| {
            build(window, cx)
                .h(px(crate::theme::CONTROL_HEIGHT))
                .text_size(px(META_SIZE))
                .flex_shrink_0()
        });
        let pill_bounds = self.pill_bounds.clone();
        let secondary_action = self
            .secondary_action
            .as_ref()
            .map(|build| build(pill_bounds.get(), window, cx));
        let dismiss = self.dismiss_id.map(|id| {
            crate::components::action_button(
                id,
                crate::components::ActionVariant::Outline,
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
        let has_actions = action.is_some() || secondary_action.is_some() || dismiss.is_some();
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
                .children(secondary_action)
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
        let persistent = self.persistent;
        #[cfg(target_os = "macos")]
        let glass_tint = theme.bg;
        let measured_message = self.message.clone().map(|message| {
            let text = gpui::StyledText::new(message.clone());
            let layout = text.layout().clone();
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
                        if visible == bounds
                            && bounds.size.width > px(0.)
                            && bounds.size.height > px(0.)
                            && lines <= 2
                            && layout.text() == message.as_ref()
                        {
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
        let glass_id = ((self.front || in_flow)
            && crate::composer_pill::control_glass::enabled(window))
        .then(|| format!("hull-toast-glass-{:?}", cx.entity_id()));
        div()
            .debug_selector(|| "hull-toast-content".to_owned())
            .on_prepaint(move |bounds, window, cx| {
                let visible = bounds.intersect(&window.content_mask().bounds);
                if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
                    return;
                }
                if !persistent && let Some(layer) = ToastLayer::get(window, cx) {
                    layer.update(cx, |layer, cx| {
                        let notices = &mut layer.top.notices;
                        if notices
                            .get(&key)
                            .is_some_and(|notice| notice.entity_id() == entity_id)
                        {
                            notices.start_timeout(
                                &key,
                                Duration::from_secs(8),
                                cx.background_executor().now(),
                            );
                        }
                    });
                }
            })
            .w_full()
            .flex()
            .justify_center()
            .child(
                card.debug_selector(|| "hull-toast-pill".to_owned())
                    .flex()
                    .items_center()
                    .max_w_full()
                    .min_h(px(TOAST_MIN_HEIGHT))
                    .py(px(9.))
                    .relative()
                    .when_some(self.scope.clone(), |card, scope| {
                        let popover = scope.popover.clone();
                        card.track_focus(&scope.focus)
                            .key_context("PopoverContent")
                            .on_action(move |_: &gpui_kit::base::actions::Cancel, window, cx| {
                                if let Some(popover) =
                                    popover.borrow().as_ref().and_then(|weak| weak.upgrade())
                                {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                }
                            })
                    })
                    .when(in_flow, |card| card.block_mouse_except_scroll())
                    .when(!in_flow, |card| card.occlude())
                    .pl(px(19.))
                    .pr(px(if has_actions { 9. } else { 19. }))
                    .gap(px(12.))
                    .rounded(px(TOAST_RADIUS))
                    .border_1()
                    .border_color(if self.error {
                        theme.status_error.opacity(0.30)
                    } else {
                        theme.accent.opacity(0.22)
                    })
                    .bg(theme.bg)
                    .font_family("Inter")
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .line_height(px(18.))
                    .text_center()
                    .child(
                        div()
                            .debug_selector(|| "hull-toast-message".to_owned())
                            .min_w_0()
                            .max_h(px(36.))
                            .whitespace_normal()
                            .line_clamp(2)
                            .text_ellipsis()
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
                    .when_some(self.scope.clone(), |card, scope| {
                        card.child(
                            gpui::canvas(
                                move |bounds, window, _| {
                                    *scope.hitbox.borrow_mut() = Some(
                                        window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
                                    );
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                    })
                    .with_animation(
                        ElementId::NamedInteger("toast-fade".into(), u64::from(closing)),
                        fade,
                        move |card, delta| {
                            let opacity = if closing { 1. - delta } else { delta };
                            let card = card.opacity(opacity);
                            #[cfg(target_os = "macos")]
                            let card = if let Some(id) = &glass_id {
                                card.bg(gpui::transparent_black()).child(
                                    crate::composer_pill::control_glass::underlay(
                                        id.clone(),
                                        TOAST_RADIUS,
                                        glass_tint.into(),
                                        opacity,
                                    ),
                                )
                            } else {
                                card
                            };
                            card
                        },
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

    fn advance(&mut self, window: &mut Window, cx: &mut App, paused: bool) -> bool {
        let advance = self.notices.advance(cx.background_executor().now(), paused);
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
    reserving_flow: Cell<bool>,
    advancing: bool,
}

impl RootPlugin for ToastLayer {}

impl ToastLayer {
    pub(crate) fn register(cx: &mut App) {
        Root::register_plugin(cx, |_, cx| Self {
            top: Lane::new(cx),
            reserving_flow: Cell::new(false),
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
                    let paused = Self::flow_host(window, cx) && layer.popup_blocks(window, cx);
                    if layer.top.advance(window, cx, paused) {
                        cx.notify();
                        cx.refresh_windows();
                    }
                    layer.advancing = layer.top.notices.iter().any(|(_, notice, status)| {
                        status != ToastTransitionStatus::Present || !notice.read(cx).persistent
                    });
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
    #[cfg(test)]
    fn toasts(&self, cx: &App) -> Vec<Entity<Notice>>;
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
        let notice = cx.new(|_| notice);
        let key = key.unwrap_or(Key::Unique(notice.entity_id()));
        layer.update(cx, |layer, cx| {
            let now = cx.background_executor().now();
            let lane = &mut layer.top;
            if !lane.flow_focus.contains_focused(self, cx) {
                lane.flow_scroll.scroll_to_bottom();
            }
            lane.notices.push(key, notice, ToastOptions::default(), now);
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

    #[cfg(test)]
    fn toasts(&self, cx: &App) -> Vec<Entity<Notice>> {
        let Some(layer) = ToastLayer::get(self, cx) else {
            return Vec::new();
        };
        let layer = layer.read(cx);
        layer
            .top
            .notices
            .iter()
            .map(|(_, notice, _)| notice.clone())
            .collect()
    }
}

mod placement;

#[cfg(test)]
mod tests;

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
