use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::transcript::links::{confirm_browser_open, review_web_destination};
use hull_core::workflows::decision::ReviewLink;

pub(super) fn render(links: &[ReviewLink], cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .mt(px(spacing::SM))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Review links"),
        )
        .children(links.iter().enumerate().map(|(index, link)| {
            let label = link.display_label();
            if let ReviewLink::Url { target, .. } = link
                && let Some(destination) = review_web_destination(target)
            {
                return action_button(
                    ("inbox-review-link", index),
                    ActionVariant::Ghost,
                    ActionSize::Small,
                )
                .label(label)
                .on_click(move |_, window, cx| {
                    confirm_browser_open(destination.clone(), window, cx);
                })
                .into_any_element();
            }
            div()
                .text_color(theme.text_muted)
                .text_size(px(META_SIZE))
                .child(label)
                .into_any_element()
        }))
}
