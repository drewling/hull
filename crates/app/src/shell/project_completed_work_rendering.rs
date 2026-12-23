//! The Delivered list and the page one result opens.

use super::completed_results::{
    ClearResults, CompletedResults, CompletedResultsPage, ContinuationError, NOTHING_CLEARED,
    OutcomeContentState, words::result_words,
};
use super::project_home_rendering::{project_home_section, scope_back_button};
use super::{BODY_SIZE, META_SIZE, spacing};
use crate::components::{
    ActionSize, ActionVariant, ListRow, action_button, error_state, page_title, row_list,
    section_heading,
};
use crate::project_home::{ProjectHomeModel, ProjectHomeSection};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use gpui_component::{Disableable, Icon, h_flex};
use gpui_kit::TestSupportExt;
use gpui_kit::assets::IconName;

fn seat(
    model: Option<&ProjectHomeModel>,
    id: Option<hull_core::SeatId>,
) -> Option<&hull_core::SeatView> {
    let ProjectHomeSection::Ready(seats) = &model?.seats else {
        return None;
    };
    seats
        .iter()
        .find(|seat| Some(seat.view.seat) == id)
        .map(|seat| &seat.view)
}

/// The exact revision a clear hides, so a later revision of the same work still shows.
fn dismissal(item: &hull_core::ProjectCompletedWorkItem) -> hull_core::WorkDismissalIdentity {
    hull_core::WorkDismissalIdentity {
        work_id: item.task.to_string(),
        revision: item.task_revision,
    }
}

/// The Delivered section of a project, mission or slice page; nothing when there is nothing in it.
pub(super) fn delivered_section(
    results: &Entity<CompletedResults>,
    model: Option<&ProjectHomeModel>,
    scroll: &gpui::ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Option<gpui::AnyElement> {
    let state = results.read(cx);
    let focus = state.focus.clone();
    let page = match &state.items {
        CompletedResultsPage::Loading => {
            return Some(
                div()
                    .child(super::widgets::loading_section_placeholder(
                        "Delivered",
                        3,
                        cx,
                    ))
                    .child(status_line("Loading results…", &focus, window, cx))
                    .into_any_element(),
            );
        }
        CompletedResultsPage::Failed => {
            let retry = results.downgrade();
            return Some(
                project_home_section(
                    "Delivered",
                    error_state(
                        "retry-completed-results",
                        "Couldn’t load results.",
                        state.busy(),
                        move |_, _, cx| {
                            retry
                                .update(cx, |results, cx| results.load_page(results.offset, cx))
                                .ok();
                        },
                        cx,
                    ),
                    cx,
                )
                .into_any_element(),
            );
        }
        CompletedResultsPage::Ready(page) => page,
    };
    let (items, next_offset) = (page.items.clone(), page.next_offset);
    let (offset, busy, notice, failed_offset) = (
        state.offset,
        state.busy(),
        state.notice,
        state.failed_offset,
    );
    let (scoped, undo) = (state.scope.mission().is_some(), state.undo.is_some());
    let row_focus = state.row_focus.clone();
    if items.is_empty()
        && !undo
        && notice.is_none()
        && failed_offset.is_none()
        && offset == 0
        && !focus.is_focused(window)
    {
        return None;
    }

    let header_action = |label: &'static str, clear: ClearResults| {
        let results = results.downgrade();
        let focus = focus.clone();
        action_button(label, ActionVariant::Quiet, ActionSize::Small)
            .label(label)
            .disabled(busy)
            .on_click(move |_, window, cx| {
                focus.focus(window, cx);
                results
                    .update(cx, |results, cx| results.clear(clear.clone(), cx))
                    .ok();
            })
            .into_any_element()
    };
    let header = if undo {
        Some(header_action("Undo", ClearResults::Undo))
    } else {
        items.first().map(|first| {
            if scoped {
                header_action(
                    "Clear shown",
                    ClearResults::Items(items.iter().map(dismissal).collect()),
                )
            } else {
                header_action("Clear all", ClearResults::Through(first.latest_delivery))
            }
        })
    };

    let rows = items
        .iter()
        .map(|item| {
            let task = item.task;
            let (title, summary) = result_words(item);
            let delivered_by = seat(model, item.delivered_by);
            let age = crate::format::age_label(item.delivered_at);
            let label = [
                Some(title.as_str()),
                delivered_by.map(|seat| seat.display_name.as_str()),
                Some(age.as_str()),
                summary.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
            let clear = {
                let results = results.downgrade();
                let focus = focus.clone();
                let cleared = dismissal(item);
                crate::components::quiet_icon_action(
                    format!("clear-result-{task}"),
                    gpui_component::IconName::Close,
                    ("Clear", format!("Clear {title}")),
                    cx,
                )
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    focus.focus(window, cx);
                    results
                        .update(cx, |results, cx| {
                            results.clear(
                                ClearResults::Items(std::iter::once(cleared.clone()).collect()),
                                cx,
                            );
                        })
                        .ok();
                })
            };
            let open = results.downgrade();
            let mut row = ListRow::new(format!("completed-result-{task}"), title)
                .label(label)
                .subtitle(summary)
                .detail(age)
                .action(clear)
                .on_click(move |window, cx| {
                    open.update(cx, |results, cx| results.open_result(task, window, cx))
                        .ok();
                });
            if let Some(focus) = row_focus.get(&task) {
                row = row.focus(focus);
            }
            if let Some(seat) = item.delivered_by {
                row = row.icon(crate::seat_symbol::seat_glyph(
                    seat,
                    delivered_by.and_then(|seat| seat.icon.as_deref()),
                    &cx.hull_theme(),
                ));
            }
            row
        })
        .collect::<Vec<_>>();

    let theme = cx.hull_theme();
    let mut section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(section_heading("Delivered", header, cx));
    if !rows.is_empty() {
        section = section.child(row_list(rows, Some(scroll), window, cx));
    }
    if let Some(failed) = failed_offset {
        let retry = results.downgrade();
        section = section.child(error_state(
            "retry-completed-results",
            "Couldn’t load results.",
            busy,
            move |_, _, cx| {
                retry
                    .update(cx, |results, cx| results.load_page(failed, cx))
                    .ok();
            },
            cx,
        ));
    }
    if offset > 0 || next_offset.is_some() {
        let page_button = |id: &'static str, label: &'static str, target: Option<usize>| {
            let results = results.downgrade();
            let focus = focus.clone();
            let enabled = target.is_some() && !busy;
            action_button(id, ActionVariant::Quiet, ActionSize::Small)
                .debug_selector(move || id.to_owned())
                .label(label)
                .disabled(!enabled)
                .tab_stop(enabled)
                .on_click(move |_, window, cx| {
                    let Some(target) = target else { return };
                    focus.focus(window, cx);
                    results
                        .update(cx, |results, cx| results.load_page(target, cx))
                        .ok();
                })
        };
        section = section.child(
            h_flex()
                .gap(px(spacing::SM))
                .child(page_button(
                    "completed-results-previous",
                    "Previous results",
                    (offset != 0).then(|| {
                        offset.saturating_sub(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE)
                    }),
                ))
                .child(page_button(
                    "completed-results-next",
                    "More results",
                    next_offset,
                )),
        );
    }
    let status = notice.unwrap_or(if results.read(cx).loading_offset.is_some() {
        "Loading results…"
    } else if items.is_empty() && offset > 0 {
        "No more results"
    } else {
        ""
    });
    section = section.child(status_line(status, &focus, window, cx).text_color(
        if notice.is_some_and(|notice| notice != NOTHING_CLEARED) {
            theme.status_error
        } else {
            theme.text_muted
        },
    ));
    Some(section.into_any_element())
}

/// Announces the list's state, and holds focus after a control that replaces itself.
fn status_line(
    status: &'static str,
    focus: &gpui::FocusHandle,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    h_flex().text_size(px(META_SIZE)).child(
        crate::theme::focus_ring_on(
            div()
                .id("completed-results-status")
                .role(gpui::Role::Status)
                .aria_label(status)
                .test_support(),
            focus,
            window,
            cx,
        )
        .child(status),
    )
}

/// The open result: Back, its title and seat, Clear and Follow up, the report, then its files.
pub(super) fn result_page(
    results: &Entity<CompletedResults>,
    model: Option<&ProjectHomeModel>,
    window: &mut Window,
    cx: &mut App,
) -> Option<gpui::AnyElement> {
    let state = results.read(cx);
    let open = state.open.as_ref()?;
    let theme = cx.hull_theme();
    let item = open.item.clone();
    let report = &open.report;
    let (text, more, loading, error, missing) = (
        report.text.clone(),
        report.next.is_some(),
        report.loading,
        report.error,
        report.content == OutcomeContentState::Missing,
    );
    let evidence = report.evidence.clone();
    let (focus, scroll, busy, notice, scope) = (
        state.focus.clone(),
        state.scroll.clone(),
        state.busy(),
        state.notice,
        state.scope,
    );
    let project = state.selection.project();
    let (title, _) = result_words(&item);
    let delivered_by = seat(model, item.delivered_by);
    let age = crate::format::age_label(item.delivered_at);
    let byline = delivered_by.map_or_else(
        || age.clone(),
        |seat| format!("{} · {age}", seat.display_name),
    );
    let back_label = if scope.slice().is_some() {
        "Back to slice".to_owned()
    } else if scope.mission().is_some() {
        "Back to mission".to_owned()
    } else {
        format!(
            "Back to {}",
            model.map_or("project", ProjectHomeModel::project_name)
        )
    };
    let back = results.downgrade();
    let clear = results.downgrade();
    let follow_up = results.downgrade();
    let cleared = dismissal(&item);

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::MD))
        .child(
            h_flex().child(
                scope_back_button("completed-result-back", back_label)
                    .ml(px(-spacing::SM))
                    .on_click(move |_, window, cx| {
                        back.update(cx, |results, cx| results.back(window, cx)).ok();
                    }),
            ),
        )
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXS))
                        .child(crate::theme::focus_ring_on(
                            page_title(title.clone())
                                .id("completed-result-title")
                                .role(gpui::Role::Heading)
                                .aria_label(title.clone())
                                .test_support(),
                            &focus,
                            window,
                            cx,
                        ))
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(byline),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(spacing::XS))
                        .child(
                            action_button(
                                "completed-result-clear",
                                ActionVariant::Quiet,
                                ActionSize::Default,
                            )
                            .label("Clear")
                            .accessibility_label(format!("Clear {title}"))
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                clear
                                    .update(cx, |results, cx| {
                                        results.focus.focus(window, cx);
                                        results.clear(
                                            ClearResults::Items(
                                                std::iter::once(cleared.clone()).collect(),
                                            ),
                                            cx,
                                        );
                                    })
                                    .ok();
                            }),
                        )
                        .when(item.delivered_by.is_some(), |actions| {
                            actions.child(
                                action_button(
                                    "completed-result-follow-up",
                                    ActionVariant::Default,
                                    ActionSize::Default,
                                )
                                .label("Follow up")
                                .accessibility_label(format!("Follow up on {title}"))
                                .on_click(move |_, _, cx| {
                                    follow_up
                                        .update(cx, |results, cx| results.follow_up(cx))
                                        .ok();
                                }),
                            )
                        }),
                ),
        )
        .children(notice.map(|notice| {
            div()
                .id("completed-result-notice")
                .role(gpui::Role::Status)
                .aria_label(notice)
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(notice)
                .test_support()
        }));

    if !text.is_empty() {
        content = content.child(report_text(results, &item, text, more, cx));
    }
    match error {
        Some(ContinuationError::Request) => {
            let retry = results.downgrade();
            content = content.child(error_state(
                "retry-completed-report",
                "Couldn’t load the report.",
                busy,
                move |_, _, cx| {
                    retry.update(cx, |results, cx| results.load_report(cx)).ok();
                },
                cx,
            ));
        }
        Some(ContinuationError::Changed) => {
            let retry = results.downgrade();
            content = content.child(error_state(
                "retry-completed-report",
                "This result changed while loading.",
                busy,
                move |_, _, cx| {
                    retry.update(cx, |results, cx| results.refresh(cx)).ok();
                },
                cx,
            ));
        }
        None if loading => {
            content = content.child(crate::components::loading_status(
                "completed-report-loading",
                "Loading report…",
                cx,
            ));
        }
        None if missing => {
            content = content.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("No report is available."),
            );
        }
        None => {}
    }

    let files = item
        .outcome_revision
        .map(|outcome_revision| {
            evidence
                .iter()
                .zip(0_u64..)
                .map(|(artifact, index)| {
                    let name = file_name(artifact.path.as_str());
                    let mut row = ListRow::new(format!("completed-result-evidence-{index}"), name)
                        .icon(
                            Icon::new(IconName::FileText)
                                .size(px(crate::theme::ICON_SIZE))
                                .text_color(theme.text_muted),
                        );
                    if let Some(seat) = item.delivered_by {
                        let selection = hull_core::WorkEvidenceArtifactSelection {
                            project,
                            task: item.task,
                            outcome_revision,
                            evidence_index: index,
                        };
                        let results = results.downgrade();
                        row = row.chevron().on_click(move |_, cx| {
                            results
                                .update(cx, |results, cx| {
                                    results.open_evidence(seat, selection, cx);
                                })
                                .ok();
                        });
                    }
                    row
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !files.is_empty() {
        let files = row_list(files, Some(&scroll), window, cx);
        content = content.child(project_home_section("Files", files, cx));
    }
    Some(
        super::project_home_rendering::page_frame("project-result-scroll", &scroll, content, cx)
            .into_any_element(),
    )
}

fn file_name(path: &str) -> String {
    let name = crate::format::without_control_and_bidi(if path.contains("/work-evidence/") {
        "Conversation evidence"
    } else {
        path.rsplit('/').next().unwrap_or("Evidence")
    });
    if name.is_empty() {
        "Evidence".to_owned()
    } else {
        name
    }
}

/// The report as written. Links work once it is complete, since a partial one may end inside a path.
fn report_text(
    results: &Entity<CompletedResults>,
    item: &hull_core::ProjectCompletedWorkItem,
    text: String,
    incomplete: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let results = results.downgrade();
    let path_context = item.path_context.clone();
    let markdown = gpui_kit::base::text::TextView::markdown(
        format!("completed-result-markdown-{}", item.task),
        if incomplete {
            text.clone()
        } else {
            crate::transcript::links::linkify_paths(&text, &[]).into_owned()
        },
    )
    .image_source(crate::transcript::links::suppress_image)
    .link(move |link, _| (!incomplete).then(|| link.clone()))
    .on_link_click(move |url, _, window, cx| {
        if incomplete {
            return;
        }
        let (path, fragment) = match crate::transcript::links::resolve_link(url, None) {
            Some(crate::transcript::links::OpenLink::Web(destination)) => {
                return crate::transcript::links::open_browser(destination, cx);
            }
            Some(crate::transcript::links::OpenLink::File(path, _)) => (path, None),
            Some(crate::transcript::links::OpenLink::Html(path, fragment)) => (path, fragment),
            None => return crate::transcript::links::notify_file_unavailable(window, cx),
        };
        results
            .update(cx, |results, cx| {
                results.open_result_file(path_context.as_ref(), path, fragment, window, cx);
            })
            .ok();
    })
    .selectable(true)
    .text_size(px(BODY_SIZE))
    .text_color(cx.hull_theme().text);
    div()
        .id("completed-result-report")
        .debug_selector(|| "completed-result-report".to_owned())
        .role(gpui::Role::Label)
        .aria_label(text)
        .w_full()
        .child(markdown)
        .test_support()
}
