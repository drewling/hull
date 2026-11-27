use gpui::{
    Anchor, App, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, px,
};
use gpui_kit::base::{
    Root, RootPlugin, ToastManager, ToastMotion, ToastOptions, ToastStack, ToastStackState,
};
use std::time::Duration;

use crate::theme::{ActiveHullTheme as _, BODY_SIZE, WIDE_TOAST_WIDTH, spacing};

pub(crate) struct ToastLayer {
    notices: ToastManager<&'static str, SharedString>,
    stack: ToastStackState,
    advancing: bool,
}

impl RootPlugin for ToastLayer {}

impl ToastLayer {
    pub(crate) fn register(cx: &mut App) {
        Root::register_plugin(cx, |_, _| Self {
            notices: ToastManager::new(ToastMotion::sonner()),
            stack: ToastStackState::default(),
            advancing: false,
        });
    }

    pub(crate) fn show(key: &'static str, text: &'static str, window: &Window, cx: &mut App) {
        let Some(root) = window.root::<Root>().flatten() else {
            return;
        };
        let Some(layer) = root.read(cx).plugin::<Self>() else {
            return;
        };
        layer.update(cx, |layer, cx| {
            layer.notices.push(
                key,
                text.into(),
                ToastOptions {
                    timeout: Some(Duration::from_secs(5)),
                },
                cx.background_executor().now(),
            );
            cx.notify();
            if !layer.advancing {
                layer.advancing = true;
                cx.spawn_in(window, async move |layer, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(32))
                            .await;
                        let active = layer.update_in(cx, |layer, _, cx| {
                            let changes = layer
                                .notices
                                .advance(cx.background_executor().now(), layer.stack.is_expanded());
                            if changes.changed {
                                cx.notify();
                            }
                            layer.advancing = !layer.notices.is_empty();
                            layer.advancing
                        });
                        if !matches!(active, Ok(true)) {
                            break;
                        }
                    }
                })
                .detach();
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn count(window: &Window, cx: &App) -> usize {
        window
            .root::<Root>()
            .flatten()
            .and_then(|root| root.read(cx).plugin::<Self>())
            .map_or(0, |layer| layer.read(cx).notices.len())
    }
}

impl Render for ToastLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = div().size_full();
        if self.notices.is_empty() {
            return surface;
        }
        let theme = cx.hull_theme();
        let viewport = window.viewport_size();
        let width = (viewport.width - px(2. * spacing::MD))
            .max(px(0.))
            .min(px(WIDE_TOAST_WIDTH));
        let stack = self.notices.visible(3).fold(
            ToastStack::new("hull-text-toasts", self.stack.clone()),
            |stack, (id, text, _)| {
                let card = div()
                    .flex()
                    .items_center()
                    .max_w_full()
                    .min_h(px(48.))
                    .px(px(20.))
                    .py(px(10.))
                    .rounded(px(24.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .line_height(px(18.))
                    .text_center()
                    .child(div().min_w_0().child(text.clone()));
                stack.item(*id, div().w_full().flex().justify_center().child(card))
            },
        );
        surface.child(
            stack
                .placement(Anchor::BottomCenter)
                .absolute()
                .bottom(px(spacing::LG))
                .left((viewport.width - width) / 2.)
                .w(width)
                .max_h(viewport.height),
        )
    }
}
