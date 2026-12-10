use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::transcript::links::{open_browser, review_web_destination};
use hull_core::workflows::decision::ReviewLink;

pub(super) fn render(
    decision: DecisionId,
    origin: Option<(ProjectId, SeatId)>,
    links: &[ReviewLink],
    cx: &mut Context<DecisionsView>,
) -> gpui::Div {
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
            let button = action_button(
                format!("inbox-review-link-{decision}-{index}"),
                ActionVariant::Quiet,
                ActionSize::Small,
            )
            .label(label.clone());
            // A click from a frame drawn before the question changed does nothing.
            let displayed = link.clone();
            let still_shown = move |view: &DecisionsView| {
                view.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == decision
                        && snapshot.request.review_links.get(index) == Some(&displayed)
                })
            };
            match link {
                ReviewLink::Url { target, .. } => {
                    if let Some(destination) = review_web_destination(target) {
                        return button
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if still_shown(view) {
                                    open_browser(destination.clone(), cx);
                                }
                            }))
                            .into_any_element();
                    }
                }
                ReviewLink::ProjectFile { target, .. } => {
                    if let Some(origin) = origin {
                        let path = target.clone();
                        return button
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if still_shown(view) {
                                    view.open_project_file(origin, &path, window, cx);
                                }
                            }))
                            .into_any_element();
                    }
                }
                ReviewLink::Artifact { .. } => {}
            }
            div()
                .text_color(theme.text_muted)
                .text_size(px(META_SIZE))
                .child(label)
                .into_any_element()
        }))
}
