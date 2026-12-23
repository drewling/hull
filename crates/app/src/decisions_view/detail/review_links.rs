use super::*;
use crate::components::{ListRow, row_list, section_heading};
use crate::transcript::links::{open_browser, review_web_destination};
use gpui_component::Icon;
use gpui_kit::assets::IconName;
use hull_core::workflows::decision::ReviewLink;

pub(super) fn render(
    decision: DecisionId,
    origin: Option<(ProjectId, SeatId)>,
    links: &[ReviewLink],
    window: &mut Window,
    cx: &mut Context<DecisionsView>,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let view = cx.weak_entity();
    let rows = links
        .iter()
        .enumerate()
        .map(|(index, link)| {
            let row = ListRow::new(
                format!("inbox-review-link-{decision}-{index}"),
                link.display_label(),
            )
            .icon(
                Icon::new(IconName::FileText)
                    .size(px(ICON_SIZE))
                    .text_color(theme.text_muted),
            );
            // A click from a frame drawn before the question changed does nothing.
            let displayed = link.clone();
            let still_shown = move |view: &DecisionsView| {
                view.state.selected().is_some_and(|snapshot| {
                    snapshot.request.id == decision
                        && snapshot.request.review_links.get(index) == Some(&displayed)
                })
            };
            let view = view.clone();
            match link {
                ReviewLink::Url { target, .. } => {
                    if let Some(destination) = review_web_destination(target) {
                        let host = url::Url::parse(target)
                            .ok()
                            .and_then(|url| url.host_str().map(str::to_owned));
                        let row = row.chevron().on_click(move |_, cx| {
                            view.update(cx, |view, cx| {
                                if still_shown(view) {
                                    open_browser(destination.clone(), cx);
                                }
                            })
                            .ok();
                        });
                        return match host {
                            Some(host) => row.detail(host),
                            None => row,
                        };
                    }
                }
                ReviewLink::ProjectFile { target, .. } => {
                    if let Some(origin) = origin {
                        let path = target.clone();
                        return row.chevron().on_click(move |window, cx| {
                            view.update(cx, |view, cx| {
                                if still_shown(view) {
                                    view.open_project_file(origin, &path, window, cx);
                                }
                            })
                            .ok();
                        });
                    }
                }
                ReviewLink::Artifact { .. } => {}
            }
            row
        })
        .collect();
    let list = row_list(rows, None, window, cx);
    div()
        .w_full()
        .mt(px(spacing::SM))
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(section_heading("Links", None, cx))
        .child(list)
}
