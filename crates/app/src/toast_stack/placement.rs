use super::*;

fn free_gaps(
    content: gpui::Bounds<gpui::Pixels>,
    horizontal: (gpui::Pixels, gpui::Pixels),
    obstructions: impl Iterator<Item = gpui::Bounds<gpui::Pixels>>,
) -> Vec<(gpui::Pixels, gpui::Pixels)> {
    let mut gaps = vec![(content.top(), content.bottom())];
    for bounds in obstructions {
        if bounds.left() >= horizontal.1 || bounds.right() <= horizontal.0 {
            continue;
        }
        let top = (bounds.top() - px(TOAST_OBSTRUCTION_GAP)).floor();
        let bottom = (bounds.bottom() + px(TOAST_OBSTRUCTION_GAP)).ceil();
        gaps = gaps
            .into_iter()
            .flat_map(|(start, end)| {
                [(start, end.min(top)), (start.max(bottom), end)]
                    .into_iter()
                    .filter(|(start, end)| end > start)
            })
            .collect();
    }
    gaps
}

fn shelf_placement(
    content: gpui::Bounds<gpui::Pixels>,
    obstructions: impl Iterator<Item = gpui::Bounds<gpui::Pixels>>,
    minimum: gpui::Pixels,
    height: gpui::Pixels,
    fallback: bool,
) -> Option<(gpui::Pixels, gpui::Pixels, gpui::Pixels)> {
    let width = (content.size.width - px(2. * spacing::LG))
        .max(px(0.))
        .min(px(WIDE_TOAST_WIDTH));
    let left = content.origin.x + (content.size.width - width) / 2.;
    let preferred =
        content.top() + px(TOAST_OBSTRUCTION_GAP).min((content.size.height - minimum).max(px(0.)));
    let mut choice = None;
    for (start, end) in free_gaps(content, (left, left + width), obstructions) {
        let available = end - start;
        if available < minimum {
            continue;
        }
        let shelf_top = preferred.max(start).min(end - height.min(available));
        let distance = (shelf_top - preferred).abs();
        if choice.is_none_or(|(best, _, _)| distance < best) {
            choice = Some((distance, shelf_top, available));
        }
    }
    let placement = choice.map_or_else(
        || {
            if fallback {
                Some((
                    preferred.min(content.bottom() - height).max(content.top()),
                    content.size.height,
                ))
            } else {
                None
            }
        },
        |(_, top, available)| Some((top, available)),
    )?;
    Some((width, placement.0, placement.1))
}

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

    pub(super) fn popup_blocks(&self, window: &Window, cx: &App) -> bool {
        let Some(root) = window.root::<Root>().flatten() else {
            return false;
        };
        let Some(content) = root.read(cx).content_bounds() else {
            return false;
        };
        let (_, minimum) = self.shelf_metrics(content.size.height, cx);
        shelf_placement(
            content,
            window.popup_obstructions(),
            minimum,
            minimum,
            false,
        )
        .is_none()
    }

    pub(crate) fn overlay(window: &Window, cx: &App) -> Option<impl gpui::IntoElement + use<>> {
        let layer = Self::get(window, cx)?;
        let layer = layer.read(cx);
        if layer.top.notices.is_empty()
            || (Self::flow_host(window, cx) && layer.popup_blocks(window, cx))
        {
            return None;
        }
        let root = window.root::<Root>().flatten()?;
        let root = root.read(cx);
        let content = root.content_bounds().unwrap_or(gpui::Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: window.viewport_size(),
        });
        let mut cap = (content.size.height / 2.)
            .max(px(TOAST_MAX_HEIGHT))
            .min(content.size.height);
        let (height, minimum) = layer.shelf_metrics(content.size.height, cx);
        let obstructions = window
            .popup_obstructions()
            .chain(
                root.content_obstructions()
                    .iter()
                    .map(|(bounds, _)| *bounds),
            )
            .chain(root.actionable_bounds().iter().copied());
        let (width, shelf_top, available) =
            shelf_placement(content, obstructions, minimum, height, true)?;
        let top = shelf_top - content.top();
        cap = cap.min(available);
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
                        .preserve_content_mask()
                        .into_any_element()
                } else {
                    item.into_any_element()
                }
            }))
    }
}
