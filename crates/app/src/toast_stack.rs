use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, ElementId,
    Entity, EntityId, FocusHandle, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::{ElementExt as _, button::Button};
use gpui_kit::base::{
    Root, RootPlugin, Toast, ToastManager, ToastMotion, ToastOptions, ToastStack, ToastStackState,
    ToastTransitionStatus,
};
use std::{any::TypeId, cell::Cell, rc::Rc, time::Duration};

use crate::theme::{ActiveHullTheme as _, BODY_SIZE, spacing};

const WIDE_TOAST_WIDTH: f32 = 400.0;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    Unique(EntityId),
    Typed(TypeId, Option<ElementId>),
}

const TOAST_RADIUS: f32 = 24.;

type Builder<T> = Rc<dyn Fn(&mut Window, &mut Context<Notice>) -> T>;

#[derive(Default)]
pub(crate) struct Notice {
    key: Option<Key>,
    top: bool,
    error: bool,
    message: Option<SharedString>,
    content: Option<Builder<AnyElement>>,
    action: Option<Builder<Button>>,
    action_focus: Option<FocusHandle>,
    action_was_focused: Rc<Cell<bool>>,
    durable: bool,
    status: Option<ToastTransitionStatus>,
    front: bool,
}

impl Notice {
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

    pub(crate) fn top(mut self) -> Self {
        self.top = true;
        self
    }

    pub(crate) fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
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
        self.durable()
    }

    pub(crate) fn durable(mut self) -> Self {
        self.durable = true;
        self
    }

    pub(crate) fn with_dismiss(self, id: &'static str) -> Self {
        self.action(move |_, cx| {
            crate::components::pill_button(Button::new(id).label("Dismiss").flex_shrink_0())
                .on_click(cx.listener(|notice, _, window, cx| notice.dismiss(window, cx)))
        })
    }

    pub(crate) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        let key = self.key.clone().unwrap_or(Key::Unique(id));
        if let Some(layer) = ToastLayer::get(window, cx) {
            let dismissed = layer.update(cx, |layer, cx| {
                let lane = layer.lane(self.top);
                lane.notices
                    .get(&key)
                    .is_some_and(|notice| notice.entity_id() == id)
                    && lane.notices.dismiss(&key, cx.background_executor().now())
            });
            if dismissed {
                if self.top
                    && self.durable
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
            }
        }
    }
}

impl Render for Notice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let action = self.action.as_ref().map(|build| build(window, cx));
        let content = self.content.as_ref().map(|build| build(window, cx));
        let mut card = Toast::new("hull-toast");
        if let Some(message) = &self.message {
            card = card.aria_label(message.clone());
        }
        if let Some(status) = self.status {
            card = card.transition_status(status);
        }
        let closing = self.status == Some(ToastTransitionStatus::Ending);
        let in_flow = self.top && self.durable && ToastLayer::flow_host(window, cx);
        let action = action.map(|button| {
            let Some(layer) = ToastLayer::get(window, cx).filter(|_| in_flow) else {
                return button.into_any_element();
            };
            let scroll = layer.read(cx).top.flow_scroll.clone();
            let focus = self
                .action_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            let action_focus = focus.clone();
            let was_focused = self.action_was_focused.clone();
            div()
                .track_focus(&focus)
                .on_prepaint(move |bounds, window, cx| {
                    let focused = action_focus.contains_focused(window, cx);
                    if was_focused.replace(focused) || !focused {
                        return;
                    }
                    let viewport = scroll.bounds();
                    let delta = if bounds.top() < viewport.top() {
                        viewport.top() - bounds.top()
                    } else if bounds.bottom() > viewport.bottom() {
                        viewport.bottom() - bounds.bottom()
                    } else {
                        px(0.)
                    };
                    if delta != px(0.) {
                        let mut offset = scroll.offset();
                        let next = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
                        if next != offset.y {
                            offset.y = next;
                            scroll.set_offset(offset);
                            cx.refresh_windows();
                        }
                    }
                })
                .child(button)
                .into_any_element()
        });
        #[cfg(target_os = "macos")]
        let glass_id = ((self.front || in_flow)
            && crate::composer_pill::control_glass::enabled(window))
        .then(|| format!("hull-toast-glass-{:?}", cx.entity_id()));
        div()
            .debug_selector(|| "hull-toast-content".to_owned())
            .w_full()
            .flex()
            .justify_center()
            .child(
                card.flex()
                    .items_center()
                    .max_w_full()
                    .min_h(px(48.))
                    .relative()
                    .when(in_flow, |card| card.block_mouse_except_scroll())
                    .when(!in_flow, |card| card.occlude())
                    .pl(px(20.))
                    .pr(px(if action.is_some() { 10. } else { 20. }))
                    .py(px(if action.is_some() { 9. } else { 10. }))
                    .gap(px(12.))
                    .rounded(px(TOAST_RADIUS))
                    .border_1()
                    .border_color(if self.error {
                        theme.status_error.opacity(0.30)
                    } else {
                        theme.accent.opacity(0.22)
                    })
                    .bg(theme.bg)
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .line_height(px(18.))
                    .text_center()
                    .child(
                        div()
                            .min_w_0()
                            .children(self.message.clone())
                            .children(content),
                    )
                    .children(action)
                    .with_animation(
                        ElementId::NamedInteger("toast-fade".into(), u64::from(closing)),
                        Animation::new(Duration::from_millis(if closing { 200 } else { 400 })),
                        move |card, delta| {
                            let opacity = if closing { 1. - delta } else { delta };
                            let card = card.opacity(opacity);
                            #[cfg(target_os = "macos")]
                            let card = if let Some(id) = &glass_id {
                                card.bg(gpui::transparent_black()).child(
                                    crate::composer_pill::control_glass::backplate_with_opacity(
                                        id.clone(),
                                        TOAST_RADIUS,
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
    stack: ToastStackState,
    focus: FocusHandle,
    flow_focus: FocusHandle,
    flow_scroll: ScrollHandle,
    flow_bottom: Rc<Cell<gpui::Pixels>>,
    split: bool,
}

impl Lane {
    fn new(split: bool, cx: &mut App) -> Self {
        Self {
            notices: ToastManager::new(ToastMotion::sonner()),
            stack: ToastStackState::default(),
            focus: cx.focus_handle().tab_stop(true),
            flow_focus: cx.focus_handle().tab_stop(true),
            flow_scroll: ScrollHandle::default(),
            flow_bottom: Rc::new(Cell::new(px(0.))),
            split,
        }
    }

    fn sync(&self, cx: &mut App) {
        // ToastStack paints the newest mounted item in front, including during its exit.
        let front = |durable| {
            self.notices
                .iter()
                .rev()
                .find(|(_, notice, _)| !self.split || notice.read(cx).durable == durable)
                .map(|(_, notice, _)| notice.entity_id())
        };
        let transient_front = front(false);
        let durable_front = front(true);
        for (_, notice, status) in self.notices.iter() {
            let is_front = if notice.read(cx).durable {
                durable_front
            } else {
                transient_front
            } == Some(notice.entity_id());
            notice.update(cx, |notice, cx| {
                if notice.status != Some(status) || notice.front != is_front {
                    notice.status = Some(status);
                    notice.front = is_front;
                    cx.notify();
                }
            });
        }
    }

    fn advance(&mut self, window: &Window, cx: &mut App) -> bool {
        let changed = self
            .notices
            .advance(
                cx.background_executor().now(),
                self.stack.is_expanded()
                    || self.focus.contains_focused(window, cx)
                    || self.flow_focus.contains_focused(window, cx),
            )
            .changed;
        if changed {
            self.sync(cx);
        }
        changed
    }

    fn render(
        &self,
        id: &'static str,
        anchor: Anchor,
        durable: Option<bool>,
        cx: &App,
    ) -> ToastStack {
        let entries: Vec<_> = self
            .notices
            .iter()
            .filter(|(_, notice, _)| {
                durable.is_none_or(|durable| notice.read(cx).durable == durable)
            })
            .collect();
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
    bottom: Lane,
    advancing: bool,
}

impl RootPlugin for ToastLayer {}

impl ToastLayer {
    pub(crate) fn register(cx: &mut App) {
        Root::register_plugin(cx, |_, cx| Self {
            top: Lane::new(true, cx),
            bottom: Lane::new(false, cx),
            advancing: false,
        });
    }

    fn get(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>().flatten()?.read(cx).plugin::<Self>()
    }

    fn flow_host(window: &Window, cx: &App) -> bool {
        window.root::<Root>().flatten().is_some_and(|root| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<crate::shell::AppShell>()
                .is_ok()
        })
    }

    fn top_in_flow(&self, cx: &App) -> bool {
        self.top
            .notices
            .iter()
            .any(|(_, notice, _)| notice.read(cx).durable)
    }

    pub(crate) fn flow_top(window: &Window, cx: &App) -> Option<impl gpui::IntoElement + use<>> {
        let layer = Self::get(window, cx)?;
        let layer = layer.read(cx);
        if !layer.top_in_flow(cx) {
            return None;
        }
        let viewport = window.viewport_size();
        let width = (viewport.width - px(2. * spacing::LG))
            .max(px(0.))
            .min(px(WIDE_TOAST_WIDTH));
        let max_height = ((viewport.height - px(crate::shell::TITLEBAR_HEIGHT)).max(px(0.)) / 2.
            - px(2. * spacing::XS))
        .max(px(0.));
        let flow_bottom = layer.top.flow_bottom.clone();
        Some(
            div()
                .id("hull-toasts-flow")
                .bg(cx.hull_theme().bg)
                .w_full()
                .flex_shrink_0()
                .py(px(spacing::XS))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("hull-toasts-flow-scroll")
                        .debug_selector(|| "hull-toasts-flow-scroll".to_owned())
                        .w(width)
                        .max_w_full()
                        .min_h(px(48.).min(max_height))
                        .max_h(max_height)
                        .overflow_y_scroll()
                        .track_focus(&layer.top.flow_focus)
                        .track_scroll(&layer.top.flow_scroll)
                        .on_prepaint(move |bounds, _, cx| {
                            if flow_bottom.replace(bounds.bottom()) != bounds.bottom() {
                                cx.refresh_windows();
                            }
                        })
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XS))
                        .children(
                            layer
                                .top
                                .notices
                                .iter()
                                .filter(|(_, notice, _)| notice.read(cx).durable)
                                .map(|(_, notice, _)| div().flex_shrink_0().child(notice.clone())),
                        ),
                ),
        )
    }

    fn lane(&mut self, top: bool) -> &mut Lane {
        if top { &mut self.top } else { &mut self.bottom }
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
                    if layer.top.advance(window, cx) | layer.bottom.advance(window, cx) {
                        cx.notify();
                        cx.refresh_windows();
                    }
                    layer.advancing =
                        !layer.top.notices.is_empty() || !layer.bottom.notices.is_empty();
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
        let flow_host = Self::flow_host(window, cx);
        let stack = |lane: &Lane, id, anchor, gutter, durable| {
            let width = (viewport.width - px(2. * gutter))
                .max(px(0.))
                .min(px(WIDE_TOAST_WIDTH));
            lane.render(id, anchor, durable, cx)
                .absolute()
                .w(width)
                .max_h(viewport.height)
                .left((viewport.width - width) / 2.)
        };
        div()
            .size_full()
            .children(
                self.top
                    .notices
                    .iter()
                    .any(|(_, notice, _)| !flow_host || !notice.read(cx).durable)
                    .then(|| {
                        stack(
                            &self.top,
                            "hull-toasts-top",
                            Anchor::TopCenter,
                            spacing::LG,
                            flow_host.then_some(false),
                        )
                        .top(if flow_host && self.top_in_flow(cx) {
                            self.top.flow_bottom.get() + px(spacing::XS)
                        } else {
                            gpui_component::notification::NotificationSettings::default()
                                .margins
                                .top
                                + px(spacing::XXS)
                        })
                    }),
            )
            .children((!self.bottom.notices.is_empty()).then(|| {
                stack(
                    &self.bottom,
                    "hull-toasts-bottom",
                    Anchor::BottomCenter,
                    spacing::MD,
                    None,
                )
                .bottom(px(spacing::LG))
            }))
    }
}

pub(crate) trait ToastWindowExt {
    fn push_toast(&self, notice: Notice, cx: &mut App);
    fn remove_toast<T: 'static>(&self, cx: &mut App);
    fn remove_toast1<T: 'static>(&self, key: impl Into<ElementId>, cx: &mut App);
    #[cfg(test)]
    fn toasts(&self, cx: &App) -> Vec<Entity<Notice>>;
}

impl ToastWindowExt for Window {
    fn push_toast(&self, notice: Notice, cx: &mut App) {
        let Some(layer) = ToastLayer::get(self, cx) else {
            return;
        };
        let top = notice.top;
        let timeout = (!notice.durable).then_some(Duration::from_secs(5));
        let key = notice.key.clone();
        let notice = cx.new(|_| notice);
        let key = key.unwrap_or(Key::Unique(notice.entity_id()));
        layer.update(cx, |layer, cx| {
            let now = cx.background_executor().now();
            let lane = layer.lane(top);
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

    #[cfg(test)]
    fn toasts(&self, cx: &App) -> Vec<Entity<Notice>> {
        let Some(layer) = ToastLayer::get(self, cx) else {
            return Vec::new();
        };
        let layer = layer.read(cx);
        [&layer.bottom, &layer.top]
            .into_iter()
            .flat_map(|lane| lane.notices.iter().map(|(_, notice, _)| notice.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests;

fn remove(window: &Window, key: Key, cx: &mut App) {
    if let Some(layer) = ToastLayer::get(window, cx) {
        layer.update(cx, |layer, cx| {
            let now = cx.background_executor().now();
            for lane in [&mut layer.top, &mut layer.bottom] {
                if lane.notices.dismiss(&key, now) {
                    lane.sync(cx);
                }
            }
            cx.notify();
        });
    }
}
