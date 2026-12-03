use super::*;

impl ToastLayer {
    pub(crate) fn overlay(window: &Window, cx: &App) -> Option<impl gpui::IntoElement + use<>> {
        let layer = Self::get(window, cx)?;
        let layer = layer.read(cx);
        if layer.top.notices.is_empty() {
            return None;
        }
        let root = window.root::<Root>().flatten()?;
        let root = root.read(cx);
        let content = root.content_bounds().unwrap_or(gpui::Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: window.viewport_size(),
        });
        let width = (content.size.width - px(2. * spacing::LG))
            .max(px(0.))
            .min(px(WIDE_TOAST_WIDTH));
        let mut cap = (content.size.height / 2.)
            .max(px(TOAST_HEIGHT))
            .min(content.size.height);
        let count = layer.top.notices.iter().count();
        let height =
            px(TOAST_HEIGHT * count as f32 + spacing::XS * count.saturating_sub(1) as f32).min(cap);
        let mut bottom = px(TOAST_BOTTOM_MARGIN);
        let left = content.origin.x + (content.size.width - width) / 2.;
        let right = left + width;
        let minimum = px(TOAST_HEIGHT).min(content.size.height);
        if let Some((obstruction, anchor_above)) = root.content_obstruction() {
            let shelf_bottom = content.bottom() - bottom;
            let shelf_top = shelf_bottom - height;
            let overlaps_horizontal = obstruction.left() < right && obstruction.right() > left;
            let overlaps_vertical = obstruction.top() < shelf_bottom + px(TOAST_OBSTRUCTION_GAP)
                && obstruction.bottom() > shelf_top - px(TOAST_OBSTRUCTION_GAP);
            if overlaps_horizontal && (anchor_above || overlaps_vertical) {
                let above = obstruction.top() - px(TOAST_OBSTRUCTION_GAP) - content.top();
                let below = content.bottom() - obstruction.bottom() - px(TOAST_OBSTRUCTION_GAP);
                if above >= minimum {
                    bottom = bottom.max(content.size.height - above);
                } else if below >= minimum {
                    bottom = px(TOAST_OBSTRUCTION_GAP).min((below - minimum).max(px(0.)));
                    cap = cap.min(below - bottom);
                } else {
                    bottom = (content.size.height - minimum).max(px(0.));
                }
            }
        }
        bottom = bottom.min((content.size.height - px(TOAST_HEIGHT)).max(px(0.)));
        let mut popups = window.popup_obstructions().peekable();
        if popups.peek().is_some() {
            let mut gaps = vec![(content.top(), content.bottom())];
            for obstruction in popups
                .chain(root.actionable_bounds().iter().copied())
                .chain(root.content_obstruction().map(|(bounds, _)| bounds))
            {
                if obstruction.left() >= right || obstruction.right() <= left {
                    continue;
                }
                let top = (obstruction.top() - px(TOAST_OBSTRUCTION_GAP)).floor();
                let bottom = (obstruction.bottom() + px(TOAST_OBSTRUCTION_GAP)).ceil();
                gaps = gaps
                    .into_iter()
                    .flat_map(|(start, end)| {
                        [(start, end.min(top)), (start.max(bottom), end)]
                            .into_iter()
                            .filter(|(start, end)| end > start)
                    })
                    .collect();
            }
            let preferred = content.bottom() - bottom;
            let mut choice = None;
            for (start, end) in gaps {
                let available = end - start;
                if available < minimum {
                    continue;
                }
                let shelf_height = height.min(available);
                let shelf_bottom = preferred.max(start + shelf_height).min(end);
                let distance = (shelf_bottom - preferred).abs();
                if choice.is_none_or(|(best, _, _)| distance < best) {
                    choice = Some((distance, shelf_bottom, available));
                }
            }
            if let Some((_, shelf_bottom, available)) = choice {
                bottom = content.bottom() - shelf_bottom;
                cap = cap.min(available);
            }
        }
        let max_height = cap.min((content.size.height - bottom).max(px(0.)));
        let scroll = &layer.top.flow_scroll;
        if scroll.bounds().size.height > max_height
            && scroll.offset().y <= -scroll.max_offset().y
            && !layer.top.flow_focus.contains_focused(window, cx)
        {
            scroll.scroll_to_bottom();
        }
        Some(
            div()
                .id("hull-toasts-flow")
                .absolute()
                .bottom(bottom)
                .left_0()
                .right_0()
                .w_full()
                .flex()
                .justify_center()
                .child(layer.flow_content(width, max_height, cx)),
        )
    }

    pub(crate) fn compact_chat_overlay(
        window: &Window,
        cx: &App,
    ) -> impl gpui::IntoElement + use<> {
        let content = if Self::flow_host(window, cx) {
            Self::get(window, cx).and_then(|layer| {
                let layer = layer.read(cx);
                (!layer.top.notices.is_empty()).then(|| {
                    let bounds = window
                        .root::<Root>()
                        .flatten()
                        .and_then(|root| root.read(cx).content_bounds())
                        .unwrap_or(gpui::Bounds {
                            origin: gpui::point(px(0.), px(0.)),
                            size: window.viewport_size(),
                        });
                    let width = (bounds.size.width - px(2. * spacing::LG))
                        .max(px(0.))
                        .min(px(WIDE_TOAST_WIDTH));
                    let (left, width) =
                        compact_flow_position(bounds, width, window.popup_obstructions());
                    gpui::deferred(
                        div()
                            .absolute()
                            .top(px(TOAST_OBSTRUCTION_GAP))
                            .left(left - bounds.origin.x)
                            .w(width)
                            .flex()
                            .justify_center()
                            .child(layer.flow_content(width, px(TOAST_HEIGHT), cx)),
                    )
                    .with_priority(gpui_kit::base::POPUP_PRIORITY)
                    .preserve_content_mask()
                })
            })
        } else {
            None
        };
        div()
            .id("compact-chat-notice-overlay")
            .debug_selector(|| "compact-chat-notice-overlay".to_owned())
            .relative()
            .w_full()
            .h(px(0.))
            .flex_shrink_0()
            .children(content)
    }

    fn flow_content(
        &self,
        width: gpui::Pixels,
        max_height: gpui::Pixels,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id("hull-toasts-flow-scroll")
            .debug_selector(|| "hull-toasts-flow-scroll".to_owned())
            .w(width)
            .max_w_full()
            .min_h(px(TOAST_HEIGHT).min(max_height))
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
                        .with_priority(gpui_kit::base::POPUP_PRIORITY)
                        .preserve_content_mask()
                        .into_any_element()
                } else {
                    item.into_any_element()
                }
            }))
    }
}

pub(super) fn compact_flow_position(
    content: gpui::Bounds<gpui::Pixels>,
    width: gpui::Pixels,
    popups: impl Iterator<Item = gpui::Bounds<gpui::Pixels>>,
) -> (gpui::Pixels, gpui::Pixels) {
    let mut regions = vec![(content.left(), content.right())];
    for popup in popups {
        if popup.bottom() <= content.top() || popup.top() >= content.bottom() {
            continue;
        }
        regions = regions
            .into_iter()
            .flat_map(|(start, end)| {
                [
                    (start, end.min(popup.left())),
                    (start.max(popup.right()), end),
                ]
                .into_iter()
                .filter(|(start, end)| end > start)
            })
            .collect();
    }

    let required_width = width + px(2. * TOAST_OBSTRUCTION_GAP);
    let mut best: Option<(gpui::Pixels, gpui::Pixels, gpui::Pixels)> = None;
    for (start, end) in regions {
        if end - start < required_width {
            continue;
        }
        let distance = (start + (end - start) / 2. - content.center().x).abs();
        if best.is_none_or(|(_, _, best_distance)| distance < best_distance) {
            best = Some((start, end, distance));
        }
    }

    let Some((start, end, _)) = best else {
        return (content.origin.x + (content.size.width - width) / 2., width);
    };
    (start + (end - start - width) / 2., width)
}
