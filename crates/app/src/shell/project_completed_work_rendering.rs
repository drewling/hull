//! The Delivered list and the page one result opens.

use super::completed_results::{
    ClearResults, CompletedResults, CompletedResultsPage, ContinuationError, NOTHING_CLEARED,
    OutcomeContentState, words::result_words,
};
use super::project_home_rendering::project_home_section;
use super::{BODY_SIZE, META_SIZE, spacing};
use crate::components::{
    ActionSize, ActionVariant, ListRow, action_button, back_button, error_state, page_title,
    row_list, section_heading,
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

/// Project home's Delivered section; nothing when there is nothing in it.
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
                                .update(cx, |results, cx| results.load(results.shown, cx))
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
    let (items, has_more) = (page.items.clone(), page.has_more);
    let (shown, busy, notice, loading, failed) = (
        state.shown,
        state.busy(),
        state.notice,
        state.loading,
        state.failed,
    );
    let loading_more = loading.is_some_and(|count| count > shown);
    let undo = state.undo.is_some();
    let row_focus = state.row_focus.clone();
    if items.is_empty()
        && !undo
        && notice.is_none()
        && failed.is_none()
        && !focus.is_focused(window)
    {
        return None;
    }

    let header_action = |label: &'static str, clear: ClearResults| {
        let results = results.downgrade();
        let focus = focus.clone();
        action_button(label, ActionVariant::Default, ActionSize::Small)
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
        items
            .first()
            .map(|first| header_action("Clear all", ClearResults::Through(first.latest_delivery)))
    };

    let rows = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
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
                // Focus goes to the row that takes this one's place, so Tab carries on from here.
                let next = items
                    .get(index + 1)
                    .or_else(|| items.get(index.checked_sub(1)?))
                    .and_then(|next| row_focus.get(&next.task))
                    .unwrap_or(&focus)
                    .clone();
                let cleared = dismissal(item);
                crate::components::quiet_icon_action(
                    format!("clear-result-{task}"),
                    gpui_component::IconName::Close,
                    ("Clear", format!("Clear {title}")),
                    cx,
                )
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    next.focus(window, cx);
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
    let more = shown + hull_core::PROJECT_COMPLETED_WORK_PAGE_SIZE;
    if let Some(failed) = failed {
        let retry = results.downgrade();
        section = section.child(error_state(
            "retry-completed-results",
            if failed > shown {
                "Couldn’t load more results."
            } else {
                "Couldn’t load results."
            },
            busy,
            move |_, _, cx| {
                retry
                    .update(cx, |results, cx| results.load(failed, cx))
                    .ok();
            },
            cx,
        ));
    } else if loading_more {
        section = section.child(h_flex().child(crate::hull_spinner::hull_spinner(
            crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
            true,
            cx,
        )));
    } else if has_more {
        let show_more = results.downgrade();
        let focus = focus.clone();
        section = section.child(
            h_flex().child(
                action_button(
                    "completed-results-more",
                    ActionVariant::Default,
                    ActionSize::Small,
                )
                .debug_selector(|| "completed-results-more".to_owned())
                .label("Show more")
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    focus.focus(window, cx);
                    show_more
                        .update(cx, |results, cx| results.load(more, cx))
                        .ok();
                }),
            ),
        );
    }
    let status = notice.unwrap_or(if loading_more {
        "Loading results…"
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
    let (focus, scroll, busy, notice) = (
        state.focus.clone(),
        state.scroll.clone(),
        state.busy(),
        state.notice,
    );
    let project = state.selection.project();
    // A result opened from its mission may already be cleared, so it has nothing to clear.
    let listed = matches!(&state.items, CompletedResultsPage::Ready(page)
        if page.items.iter().any(|listed| listed.task == item.task));
    let (title, _) = result_words(&item);
    let delivered_by = seat(model, item.delivered_by);
    let age = crate::format::age_label(item.delivered_at);
    let byline = delivered_by.map_or_else(
        || age.clone(),
        |seat| format!("{} · {age}", seat.display_name),
    );
    let back_name = model.map_or("project", ProjectHomeModel::project_name);
    let back = results.downgrade();
    let back = back_button("completed-result-back", back_name).on_click(move |_, window, cx| {
        back.update(cx, |results, cx| results.back(window, cx)).ok();
    });
    let clear = results.downgrade();
    let follow_up = results.downgrade();
    let cleared = dismissal(&item);

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::MD))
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
                            // The ring's border sits outside the title's place in the frame.
                            page_title(title.clone())
                                .mt(px(-1.))
                                .ml(px(-1.))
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
                        .when(listed, |actions| {
                            actions.child(
                                action_button(
                                    "completed-result-clear",
                                    ActionVariant::Default,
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
                        })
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
                        .icon(Icon::new(IconName::FileText).text_color(theme.text_muted));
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
        super::project_home_rendering::page_frame(
            "project-result-scroll",
            &scroll,
            Some(back),
            content,
            cx,
        )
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
