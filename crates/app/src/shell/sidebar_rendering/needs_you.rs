#[allow(clippy::wildcard_imports)]
use super::super::*;
use super::{sidebar_tree_group_heading, sidebar_tree_status};

pub(super) fn needs_you_sidebar_section(
    home: &crate::project_home::ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    collapse_for_project_home: bool,
) -> impl IntoElement {
    use crate::project_home::ProjectHomeSection;

    let mut section = div().w_full().flex().flex_col();
    match &home.needs_you {
        ProjectHomeSection::Loading => {
            section = section.child(sidebar_tree_status("Loading Needs you…", theme));
        }
        ProjectHomeSection::Failed(_) => {
            section = section.child(sidebar_tree_status("Needs you unavailable", theme));
        }
        ProjectHomeSection::Ready(needs_you) if needs_you.rows.is_empty() => {}
        ProjectHomeSection::Ready(needs_you) => {
            let visible_rows = home.visible_needs_you_rows().unwrap_or_default();
            if visible_rows.is_empty() && needs_you.next.is_none() {
                return section;
            }
            if collapse_for_project_home {
                let expanded = home.sidebar_needs_you_expanded;
                let weak = shell.clone();
                section = section.child(
                    Button::new("sidebar-needs-you-toggle")
                        .ghost()
                        .rounded_none()
                        .w_full()
                        .h(px(crate::theme::SIDEBAR_GROUP_HEADING_HEIGHT))
                        .mt(px(crate::theme::SIDEBAR_GROUP_HEADING_MARGIN_TOP))
                        .pl(px(crate::theme::SIDEBAR_TREE_INDENT))
                        .pr(px(crate::theme::SIDEBAR_TREE_RIGHT_INSET))
                        .justify_between()
                        .text_size(px(LABEL_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .accessibility_label(if expanded {
                            "Collapse Needs you questions"
                        } else {
                            "Expand Needs you questions"
                        })
                        .child("Needs you")
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(crate::theme::SIDEBAR_DISCLOSURE_ICON_SIZE)),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |shell, cx| {
                                if let Some(home) = shell.project_home.as_mut() {
                                    home.sidebar_needs_you_expanded =
                                        !home.sidebar_needs_you_expanded;
                                }
                                cx.notify();
                            });
                        }),
                );
                if expanded {
                    for (index, row) in visible_rows.iter().take(SIDEBAR_NEEDS_YOU_ROWS).enumerate()
                    {
                        section = section.child(needs_you_question_row(index, row, theme, shell));
                    }
                    if let Some(label) =
                        needs_you_more_label(visible_rows.len(), needs_you.next.is_some())
                    {
                        section =
                            section.child(needs_you_more_row(label, home.project, theme, shell));
                    }
                }
            } else {
                section = section.child(sidebar_tree_group_heading("Needs you", theme));
                for (index, row) in visible_rows.iter().take(SIDEBAR_NEEDS_YOU_ROWS).enumerate() {
                    section = section.child(needs_you_question_row(index, row, theme, shell));
                }
                if let Some(label) =
                    needs_you_more_label(visible_rows.len(), needs_you.next.is_some())
                {
                    section = section.child(needs_you_more_row(label, home.project, theme, shell));
                }
            }
        }
    }
    section
}

/// A question row reads like a seat row: 13px title, and a muted "{seat} asks" line when known.
fn needs_you_question_row(
    index: usize,
    row: &crate::project_home::NeedsYouRow,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let decision = row.decision.request.id;
    let project = row.decision.request.scope.project();
    let title = row.decision.request.question.clone();
    let age = crate::format::relative_age_since(row.decision.request.created_at);
    let asker = row
        .requester_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .map(|name| format!("{name} asks"));
    let accessibility = match &asker {
        Some(asker) => format!("{title}, {asker}, waiting {age}"),
        None => format!("{title}, waiting {age}"),
    };
    let weak = shell.clone();
    Button::new(("sidebar-needs-you", index))
        .ghost()
        .rounded_none()
        .w_full()
        .h(px(if asker.is_some() {
            crate::theme::SIDEBAR_DETAIL_ROW_HEIGHT
        } else {
            SEAT_ROW_HEIGHT
        }))
        .min_w_0()
        .pl(px(spacing::XL + spacing::XS / 2.))
        .pr(px(spacing::XL + spacing::XS / 2.))
        .justify_start()
        .focus_visible(crate::theme::inset_focus_ring(theme))
        .accessibility_label(accessibility)
        .tooltip(title.clone())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(spacing::SM))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(BODY_SIZE))
                                .truncate()
                                .child(title),
                        )
                        .when(asker.is_none(), |this| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_faint)
                                    .child(age.clone()),
                            )
                        }),
                )
                .children(asker.map(|asker| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(format!("{asker} \u{b7} {age}"))
                })),
        )
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.open_inbox_decision(project, decision, window, cx);
            });
        })
}

fn needs_you_more_row(
    label: String,
    project: hull_core::ProjectId,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    Button::new("sidebar-needs-you-more")
        .ghost()
        .rounded_none()
        .w_full()
        .h(px(SEAT_ROW_HEIGHT))
        .min_w_0()
        .pl(px(spacing::XL + spacing::XS / 2.))
        .pr(px(spacing::XL + spacing::XS / 2.))
        .justify_start()
        .focus_visible(crate::theme::inset_focus_ring(theme))
        .accessibility_label(label.clone())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .truncate()
                .child(label),
        )
        .on_click(move |_, window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.enter_project_inbox(project, window, cx);
            });
        })
}

const SIDEBAR_NEEDS_YOU_ROWS: usize = 5;

/// Label for the row that opens the project Inbox when the sidebar cannot list every question.
/// The count is exact only when no further page exists.
fn needs_you_more_label(visible: usize, has_next_page: bool) -> Option<String> {
    let hidden = visible.saturating_sub(SIDEBAR_NEEDS_YOU_ROWS);
    match (hidden, has_next_page) {
        (0, false) => None,
        (hidden, false) => Some(format!("{hidden} more in Inbox")),
        (_, true) => Some("More in Inbox".to_owned()),
    }
}
#[cfg(test)]
mod tests {
    use super::needs_you_more_label;

    #[test]
    fn more_row_counts_only_when_every_question_is_loaded() {
        assert_eq!(needs_you_more_label(5, false), None);
        assert_eq!(
            needs_you_more_label(8, false).as_deref(),
            Some("3 more in Inbox")
        );
        assert_eq!(
            needs_you_more_label(5, true).as_deref(),
            Some("More in Inbox")
        );
        assert_eq!(
            needs_you_more_label(2, true).as_deref(),
            Some("More in Inbox")
        );
    }
}
