use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, ElementId,
    Entity, EntityId, FocusHandle, InteractiveElement as _, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::base::{
    Root, RootPlugin, Toast, ToastManager, ToastMotion, ToastOptions, ToastStack, ToastStackState,
    ToastTransitionStatus,
};
use std::{any::TypeId, rc::Rc, time::Duration};

use crate::theme::{ActiveHullTheme as _, BODY_SIZE, WIDE_TOAST_WIDTH, spacing};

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
    persistent: bool,
    error: bool,
    message: Option<SharedString>,
    content: Option<Builder<AnyElement>>,
    action: Option<Builder<Button>>,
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

    pub(crate) fn persistent(mut self) -> Self {
        self.persistent = true;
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
        self
    }

    pub(crate) fn dismiss(&mut self, window: &Window, cx: &mut Context<Self>) {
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
        let has_action = action.is_some();
        let close = div().absolute().top_1();
        // Retry keeps its full hit area; Close fits inside the 20 pt leading inset.
        let close = if has_action {
            close.left_0()
        } else {
            close.right_1()
        };
        let content = self.content.as_ref().map(|build| build(window, cx));
        let mut card = Toast::new("hull-toast");
        if let Some(status) = self.status {
            card = card.transition_status(status);
        }
        let closing = self.status == Some(ToastTransitionStatus::Ending);
        #[cfg(target_os = "macos")]
        let glass_id = (self.front && crate::composer_pill::control_glass::enabled(window))
            .then(|| format!("hull-toast-glass-{:?}", cx.entity_id()));
        div().w_full().flex().justify_center().child(
            card.flex()
                .items_center()
                .max_w_full()
                .min_h(px(48.))
                .relative()
                .group("toast")
                .occlude()
                .pl(px(20.))
                .pr(px(if action.is_some() { 10. } else { 20. }))
                .py(px(if action.is_some() { 9. } else { 10. }))
                .gap(px(12.))
                .rounded(px(TOAST_RADIUS))
                .border_1()
                .border_color(if self.error {
                    theme.status_error.opacity(0.30)
                } else {
                    theme.border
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
                .child(
                    close
                        .invisible()
                        .group_hover("toast", |this| this.visible())
                        .child(
                            Button::new("close-toast")
                                .icon(gpui_component::IconName::Close)
                                .ghost()
                                .xsmall()
                                .size(px(20.))
                                .tooltip("Dismiss notification")
                                .on_click(
                                    cx.listener(|notice, _, window, cx| notice.dismiss(window, cx)),
                                ),
                        ),
                )
                .on_aux_click(cx.listener(|notice, event: &gpui::ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        notice.dismiss(window, cx);
                    }
                }))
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
}

impl Lane {
    fn new(cx: &mut App) -> Self {
        Self {
            notices: ToastManager::new(ToastMotion::sonner()),
            stack: ToastStackState::default(),
            focus: cx.focus_handle().tab_stop(true),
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

    fn advance(&mut self, window: &Window, cx: &mut App) -> bool {
        let changed = self
            .notices
            .advance(
                cx.background_executor().now(),
                self.stack.is_expanded() || self.focus.contains_focused(window, cx),
            )
            .changed;
        if changed {
            self.sync(cx);
        }
        changed
    }

    fn render(&self, id: &'static str, anchor: Anchor) -> ToastStack {
        self.notices.visible(10).fold(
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
            top: Lane::new(cx),
            bottom: Lane::new(cx),
            advancing: false,
        });
    }

    fn get(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>().flatten()?.read(cx).plugin::<Self>()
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
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        let viewport = window.viewport_size();
        let width = (viewport.width - px(2. * spacing::MD))
            .max(px(0.))
            .min(px(WIDE_TOAST_WIDTH));
        let stack = |lane: &Lane, id, anchor| {
            lane.render(id, anchor)
                .absolute()
                .left((viewport.width - width) / 2.)
                .w(width)
                .max_h(viewport.height)
        };
        div()
            .size_full()
            .children((!self.top.notices.is_empty()).then(|| {
                stack(&self.top, "hull-toasts-top", Anchor::TopCenter).top(
                    gpui_component::notification::NotificationSettings::default()
                        .margins
                        .top
                        + px(spacing::XXS),
                )
            }))
            .children((!self.bottom.notices.is_empty()).then(|| {
                stack(&self.bottom, "hull-toasts-bottom", Anchor::BottomCenter)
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
        let timeout = (!notice.persistent).then_some(Duration::from_secs(5));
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
