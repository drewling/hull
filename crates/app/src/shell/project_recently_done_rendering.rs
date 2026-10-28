use super::*;
use crate::format::relative_age;
use gpui_component::FocusableExt;
use hull_runtime::{ProjectRecentlyDoneItem, ProjectRecentlyDoneOutcomeKind};

pub(super) fn project_home_recently_done(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let ProjectHomeSection::Ready(snapshot) = &model.recently_done else {
        return div().into_any_element();
    };
    if snapshot.project != model.project {
        return div().into_any_element();
    }

    if let Some(task) = model.opened_recently_done {
        let Some(item) = snapshot.items.iter().find(|item| item.task == task) else {
            return recently_done_missing_item(theme, shell).into_any_element();
        };
        return recently_done_detail(item, theme, shell).into_any_element();
    }
    if snapshot.items.is_empty() {
        return div().into_any_element();
    }

    let needs_you_nonempty = matches!(
        &model.needs_you,
        ProjectHomeSection::Ready(needs_you) if needs_you.rows.iter().any(|row| !model.snoozed.contains(&row.decision.request.id))
    );
    let collapsed = model
        .recently_done_expanded
        .map_or(needs_you_nonempty, |expanded| !expanded);
    let count = if snapshot.has_more {
        format!("{}+", snapshot.items.len())
    } else {
        snapshot.items.len().to_string()
    };
    let mut section =
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(spacing::XS))
            .child(recently_done_header(
                &count,
                needs_you_nonempty,
                collapsed,
                theme,
                shell,
            ));
    if !collapsed {
        let focus_handles = snapshot
            .items
            .iter()
            .enumerate()
            .map(|(index, _)| {
                window
                    .use_keyed_state(("project-home-recently-done", index), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone()
            })
            .collect::<Vec<_>>();
        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.border)
            .rounded(px(SURFACE_RADIUS))
            .overflow_hidden();
        for (index, item) in snapshot.items.iter().enumerate() {
            list = list.child(recently_done_row(
                item,
                index,
                &focus_handles,
                theme,
                shell,
                window,
                cx,
            ));
        }
        section = section.child(list);
    }
    section.into_any_element()
}

fn recently_done_header(
    count: &str,
    needs_you_nonempty: bool,
    collapsed: bool,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    if needs_you_nonempty {
        let weak = shell.clone();
        Button::new("project-home-recently-done-toggle")
            .text()
            .small()
            .ghost()
            .h(px(PROJECT_HOME_ROW_HEIGHT))
            .px(px(0.))
            .accessibility_label(if collapsed {
                format!("Expand Recently done, {count} items")
            } else {
                format!("Collapse Recently done, {count} items")
            })
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |shell, cx| {
                    if let Some(home) = shell.project_home.as_mut() {
                        let expanded = home.recently_done_expanded.unwrap_or(!needs_you_nonempty);
                        home.recently_done_expanded = Some(!expanded);
                    }
                    cx.notify();
                });
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(format!("Recently done · {count}"))
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .xsmall()
                        .text_color(theme.text_muted),
                    ),
            )
            .into_any_element()
    } else {
        div()
            .h(px(PROJECT_HOME_ROW_HEIGHT))
            .flex()
            .items_center()
            .text_size(px(META_SIZE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(format!("Recently done · {count}"))
            .into_any_element()
    }
}

fn recently_done_row(
    item: &ProjectRecentlyDoneItem,
    index: usize,
    focus_handles: &[gpui::FocusHandle],
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let title = item.title.clone();
    let outcome = match item.outcome_kind {
        ProjectRecentlyDoneOutcomeKind::Accepted if item.accepted_outcome.trim().is_empty() => {
            "Accepted".to_owned()
        }
        ProjectRecentlyDoneOutcomeKind::Accepted => {
            format!("Accepted: {}", item.accepted_outcome)
        }
    };
    let age_seconds = chrono::Utc::now()
        .signed_duration_since(item.accepted_at.as_utc())
        .num_seconds();
    let accepted_age = format!("Accepted {} ago", relative_age(age_seconds));
    let task = item.task;
    let focus_handle = focus_handles[index].clone();
    let is_focused = focus_handle.contains_focused(window, cx);
    let next = focus_handles.get(index.saturating_add(1)).cloned();
    let previous = index
        .checked_sub(1)
        .and_then(|previous| focus_handles.get(previous))
        .cloned();
    let weak = shell.clone();
    let weak_click = shell.clone();
    let row = h_flex()
        .id(("project-home-recently-done-row", index))
        .track_focus(&focus_handle)
        .tab_stop(true)
        .w_full()
        .h(px(PROJECT_HOME_ROW_HEIGHT))
        .items_center()
        .gap(px(spacing::MD))
        .px(px(spacing::MD))
        .when(index > 0, |this| {
            this.border_t_1().border_color(theme.border)
        })
        .when(is_focused, |this| this.border_color(theme.focus))
        .on_key_down(move |event, window, cx| {
            if event.is_held {
                return;
            }
            match event.keystroke.key.to_ascii_lowercase().as_str() {
                "j" | "down" => {
                    if let Some(next) = &next {
                        next.focus(window, cx);
                    }
                    window.prevent_default();
                }
                "k" | "up" => {
                    if let Some(previous) = &previous {
                        previous.focus(window, cx);
                    }
                    window.prevent_default();
                }
                "enter" | "space" => {
                    open_recently_done_item(&weak, task, cx);
                    window.prevent_default();
                }
                _ => {}
            }
        })
        .child(
            Button::new(("project-home-recently-done-open", index))
                .focus_ring(false)
                .text()
                .tab_stop(false)
                .h_full()
                .w_full()
                .px(px(0.))
                .justify_start()
                .accessibility_label(format!("Open {title}. {outcome}. {accepted_age}."))
                .child(recently_done_row_content(
                    &title,
                    &outcome,
                    &accepted_age,
                    theme,
                ))
                .on_click(move |_, _, cx| open_recently_done_item(&weak_click, task, cx)),
        );
    theme.list_row(row, is_focused)
}

fn recently_done_row_content(
    title: &str,
    outcome: &str,
    accepted_age: &str,
    theme: &Theme,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(spacing::MD))
        .child(div().size(px(8.)).rounded_full().bg(theme.status_running))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(BODY_SIZE))
                .child(title.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(outcome.to_owned()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child(accepted_age.to_owned()),
        )
}

fn open_recently_done_item(
    shell: &gpui::WeakEntity<AppShell>,
    task: hull_core::TaskId,
    cx: &mut gpui::App,
) {
    let _ = shell.update(cx, |shell, cx| {
        if let Some(home) = shell.project_home.as_mut() {
            home.opened_recently_done = Some(task);
        }
        cx.notify();
    });
}

fn recently_done_detail(
    item: &ProjectRecentlyDoneItem,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    let accepted_at = item
        .accepted_at
        .as_utc()
        .with_timezone(&chrono::Local)
        .format("%b %-d, %-I:%M %p")
        .to_string();
    let authored_outcome = if item.accepted_outcome.trim().is_empty() {
        "No outcome description was recorded.".to_owned()
    } else {
        item.accepted_outcome.clone()
    };
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(
            Button::new("recently-done-back")
                .label("Back to project")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(home) = shell.project_home.as_mut() {
                            home.opened_recently_done = None;
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .text_size(px(PAGE_TITLE_SIZE))
                .line_height(px(PAGE_TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(item.title.clone()),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(div().size(px(8.)).rounded_full().bg(theme.status_running))
                .child(format!("Accepted on {accepted_at}")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child("Outcome you accepted"),
                )
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text)
                        .child(authored_outcome),
                ),
        )
}

fn recently_done_missing_item(
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::MD))
        .child(
            Button::new("recently-done-back-missing")
                .label("Back to project")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |shell, cx| {
                        if let Some(home) = shell.project_home.as_mut() {
                            home.opened_recently_done = None;
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child("This item is no longer in Recently done."),
        )
}
