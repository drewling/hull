use super::*;

impl ToastLayer {
    fn shelf_metrics(
        &self,
        content_height: gpui::Pixels,
        cx: &App,
    ) -> (gpui::Pixels, gpui::Pixels) {
        let count = self.top.notices.iter().count();
        let (height, minimum) = self.top.notices.iter().fold(
            (
                px(spacing::XS * count.saturating_sub(1) as f32),
                px(TOAST_MIN_HEIGHT),
            ),
            |(height, minimum), (_, notice, _)| {
                let pill = notice
                    .read(cx)
                    .pill_bounds
                    .get()
                    // The measurement canvas is inside the pill's one-pixel border.
                    .map_or(px(TOAST_MAX_HEIGHT), |bounds| bounds.size.height + px(2.));
                (height + pill, minimum.max(pill))
            },
        );
        let cap = (content_height / 2.)
            .max(px(TOAST_MAX_HEIGHT))
            .min(content_height);
        (height.min(cap), minimum.min(content_height))
    }

    /// Height the top notice shelf covers, zero when no notice shows. Short-window content sits below it.
    pub(crate) fn shelf_reserve(window: &Window, cx: &App) -> gpui::Pixels {
        let (Some(layer), Some(content)) =
            (Self::get(window, cx), ContentRegion::bounds(window, cx))
        else {
            return px(0.);
        };
        let layer = layer.read(cx);
        if layer.top.notices.is_empty() {
            return px(0.);
        }
        let (height, _) = layer.shelf_metrics(content.size.height, cx);
        px(TOAST_TOP_GAP) + height
    }

    pub(crate) fn overlay(window: &Window, cx: &App) -> Option<impl gpui::IntoElement + use<>> {
        let layer = Self::get(window, cx)?;
        let layer = layer.read(cx);
        if layer.top.notices.is_empty() {
            return None;
        }
        let content = ContentRegion::bounds(window, cx).unwrap_or(gpui::Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: window.viewport_size(),
        });
        let (height, _) = layer.shelf_metrics(content.size.height, cx);
        let width = (content.size.width - px(2. * spacing::LG))
            .max(px(0.))
            .min(px(WIDE_TOAST_WIDTH));
        let top = px(TOAST_TOP_GAP).min((content.size.height - height).max(px(0.)));
        let cap = (content.size.height / 2.)
            .max(px(TOAST_MAX_HEIGHT))
            .min(content.size.height);
        let max_height = cap.min((content.size.height - top).max(px(0.)));
        Some(
            div()
                .id("hull-toasts-flow")
                .absolute()
                .top(top)
                .left_0()
                .right_0()
                .w_full()
                .flex()
                .justify_center()
                .child(layer.flow_content(window, width, max_height, cx)),
        )
    }

    fn flow_content(
        &self,
        window: &Window,
        width: gpui::Pixels,
        max_height: gpui::Pixels,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let scroll = &self.top.flow_scroll;
        let action_focused = self.top.notices.iter().any(|(_, notice, _)| {
            notice
                .read(cx)
                .action_focus
                .as_ref()
                .is_some_and(|focus| focus.contains_focused(window, cx))
        });
        if scroll.bounds().size.height > max_height
            && scroll.offset().y <= -scroll.max_offset().y
            && !self.top.flow_focus.contains_focused(window, cx)
            && !action_focused
        {
            scroll.scroll_to_bottom();
        }
        div()
            .id("hull-toasts-flow-scroll")
            .debug_selector(|| "hull-toasts-flow-scroll".to_owned())
            .w(width)
            .max_w_full()
            .min_h(px(TOAST_MIN_HEIGHT).min(max_height))
            .max_h(max_height)
            .overflow_y_scroll()
            .track_focus(&self.top.flow_focus)
            .track_scroll(&self.top.flow_scroll)
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .children(self.top.notices.iter().map(|(_, notice, _)| {
                let item = div().flex_shrink_0().child(notice.clone());
                if notice.read(cx).scope.is_some() {
                    gpui::deferred(item)
                        .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
                        .into_any_element()
                } else {
                    item.into_any_element()
                }
            }))
    }
}
