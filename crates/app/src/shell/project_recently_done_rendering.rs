use super::*;
use crate::format::relative_age;
use crate::hull_row::keyboard_focus_ring;
use gpui_component::FocusableExt;
use hull_runtime::{ProjectRecentlyDoneItem, ProjectRecentlyDoneOutcomeKind};

struct ProjectHomeRecentlyDoneFocus<'a> {
    rows: &'a [gpui::FocusHandle],
    detail: &'a gpui::FocusHandle,
}

pub(super) fn project_home_recently_done(
    model: &ProjectHomeModel,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    main_content_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut Context<AppShell>,
) -> gpui::AnyElement {
    let ProjectHomeSection::Ready(snapshot) = &model.recently_done else {
        return div().into_any_element();
    };
    if snapshot.project != model.project {
        return div().into_any_element();
    }

    let focus_handles = snapshot
        .items
        .iter()
        .map(|item| {
            let key = format!("project-home-recently-done-{:?}", item.task);
            window
                .use_keyed_state(key, cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone()
        })
        .collect::<Vec<_>>();
    let detail_focus = window
        .use_keyed_state("recently-done-back", cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let header_focus = window
        .use_keyed_state("project-home-recently-done-toggle", cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();

    let needs_you_nonempty = matches!(
        &model.needs_you,
        ProjectHomeSection::Ready(needs_you) if needs_you.rows.iter().any(|row| !model.snoozed.contains(&row.decision.request.id))
    );
    let collapsed = model
        .recently_done_expanded
        .map_or(needs_you_nonempty, |expanded| !expanded);

    if let Some(task) = model.opened_recently_done {
        let Some((index, item)) = snapshot
            .items
            .iter()
            .enumerate()
            .find(|(_, item)| item.task == task)
        else {
            let return_focus = if snapshot.items.is_empty() {
                main_content_focus
            } else {
                &header_focus
            };
            return recently_done_missing_item(theme, shell, return_focus, &detail_focus)
                .into_any_element();
        };
        let return_focus = if collapsed {
            &header_focus
        } else {
            &focus_handles[index]
        };
        return recently_done_detail(item, return_focus, &detail_focus, theme, shell)
            .into_any_element();
    }
    if snapshot.items.is_empty() {
        return div().into_any_element();
    }

    let count = if snapshot.has_more {
        format!("Latest {}", snapshot.items.len())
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
                &header_focus,
                theme,
                shell,
            ));
    if !collapsed {
        let focus = ProjectHomeRecentlyDoneFocus {
            rows: &focus_handles,
            detail: &detail_focus,
        };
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
                item, index, &focus, theme, shell, window, cx,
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
    header_focus: &gpui::FocusHandle,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> gpui::AnyElement {
    let weak = shell.clone();
    Button::new("project-home-recently-done-toggle")
        .text()
        .small()
        .ghost()
        .w_full()
        .h(px(PROJECT_HOME_ROW_HEIGHT))
        .px(px(0.))
        .justify_start()
        .track_focus(header_focus)
        .accessibility_label(if collapsed {
            format!("Expand Recently done, {count}")
        } else {
            format!("Collapse Recently done, {count}")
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
                .w_full()
                .items_center()
                .justify_start()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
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
}

fn recently_done_row(
    item: &ProjectRecentlyDoneItem,
    index: usize,
    focus: &ProjectHomeRecentlyDoneFocus<'_>,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    window: &Window,
    cx: &mut Context<AppShell>,
) -> impl IntoElement {
    let title = item.title.clone();
    let outcome = match item.outcome_kind {
        ProjectRecentlyDoneOutcomeKind::Accepted if item.accepted_outcome.trim().is_empty() => {
            "No outcome description recorded".to_owned()
        }
        ProjectRecentlyDoneOutcomeKind::Accepted => item.accepted_outcome.clone(),
    };
    let age_seconds = chrono::Utc::now()
        .signed_duration_since(item.accepted_at.as_utc())
        .num_seconds();
    let accepted_age = accepted_age_label(age_seconds);
    let task = item.task;
    let focus_handle = focus.rows[index].clone();
    let keyboard_focus = focus_handle.clone();
    let is_focused = focus_handle.contains_focused(window, cx);
    let next = focus.rows.get(index.saturating_add(1)).cloned();
    let previous = index
        .checked_sub(1)
        .and_then(|previous| focus.rows.get(previous))
        .cloned();
    let weak = shell.clone();
    let weak_click = shell.clone();
    let detail_focus_key = focus.detail.clone();
    let detail_focus_click = focus.detail.clone();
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
        .when(is_focused, |this| {
            this.rounded(px(SURFACE_RADIUS))
                .shadow(vec![keyboard_focus_ring(theme)])
        })
        .on_key_down(move |event, window, cx| {
            if event.is_held || !keyboard_focus.is_focused(window) {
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
                "enter" | "return" | "space"
                    if super::sidebar_keyboard::is_plain_activation(event) =>
                {
                    open_recently_done_item(&weak, task, &detail_focus_key, window, cx);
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
                .on_click(move |_, window, cx| {
                    open_recently_done_item(&weak_click, task, &detail_focus_click, window, cx);
                }),
        );
    theme.list_row(row, false)
}

fn accepted_age_label(elapsed_seconds: i64) -> String {
    if elapsed_seconds < 60 {
        "Accepted just now".to_owned()
    } else {
        format!("Accepted {} ago", relative_age(elapsed_seconds))
    }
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
    detail_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let detail_focus = detail_focus.clone();
    let _ = shell.update(cx, |shell, cx| {
        if let Some(home) = shell.project_home.as_mut() {
            home.opened_recently_done = Some(task);
        }
        cx.notify();
        cx.on_next_frame(window, move |_, window, cx| {
            detail_focus.focus(window, cx);
        });
    });
}

fn recently_done_detail(
    item: &ProjectRecentlyDoneItem,
    return_focus: &gpui::FocusHandle,
    detail_focus: &gpui::FocusHandle,
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
) -> impl IntoElement {
    let weak = shell.clone();
    let focus = return_focus.clone();
    let weak_key = shell.clone();
    let focus_key = return_focus.clone();
    let detail_focus = detail_focus.clone();
    let keyboard_focus = detail_focus.clone();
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
        .track_focus(&detail_focus)
        .on_key_down(move |event, window, cx| {
            if !keyboard_focus.is_focused(window)
                || !super::sidebar_keyboard::is_plain_activation(event)
            {
                return;
            }
            close_recently_done_detail(&weak_key, &focus_key, window, cx);
            window.prevent_default();
        })
        .flex()
        .flex_col()
        .w_full()
        .gap(px(PROJECT_HOME_SECTION_GAP))
        .child(
            Button::new("recently-done-back")
                .text()
                .small()
                .ghost()
                .w_full()
                .px(px(0.))
                .tab_stop(true)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_start()
                        .gap(px(spacing::XS))
                        .child(Icon::new(IconName::ChevronLeft).xsmall())
                        .child("Back to project"),
                )
                .on_click(move |_, window, cx| {
                    close_recently_done_detail(&weak, &focus, window, cx);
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

fn close_recently_done_detail(
    shell: &gpui::WeakEntity<AppShell>,
    return_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let focus = return_focus.clone();
    let _ = shell.update(cx, |shell, cx| {
        if let Some(home) = shell.project_home.as_mut() {
            home.opened_recently_done = None;
        }
        cx.notify();
        cx.on_next_frame(window, move |_, window, cx| {
            focus.focus(window, cx);
        });
    });
}

fn recently_done_missing_item(
    theme: &Theme,
    shell: &gpui::WeakEntity<AppShell>,
    return_focus: &gpui::FocusHandle,
    detail_focus: &gpui::FocusHandle,
) -> impl IntoElement {
    let weak = shell.clone();
    let focus = return_focus.clone();
    let detail_focus = detail_focus.clone();
    let weak_key = shell.clone();
    let focus_key = return_focus.clone();
    let keyboard_focus = detail_focus.clone();
    div()
        .track_focus(&detail_focus)
        .on_key_down(move |event, window, cx| {
            if !keyboard_focus.is_focused(window)
                || !super::sidebar_keyboard::is_plain_activation(event)
            {
                return;
            }
            close_recently_done_detail(&weak_key, &focus_key, window, cx);
            window.prevent_default();
        })
        .flex()
        .flex_col()
        .gap(px(spacing::MD))
        .child(
            Button::new("recently-done-back")
                .text()
                .small()
                .ghost()
                .w_full()
                .px(px(0.))
                .tab_stop(true)
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_start()
                        .gap(px(spacing::XS))
                        .child(Icon::new(IconName::ChevronLeft).xsmall())
                        .child("Back to project"),
                )
                .on_click(move |_, window, cx| {
                    close_recently_done_detail(&weak, &focus, window, cx);
                }),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .child("This item is no longer in Recently done."),
        )
}

#[cfg(test)]
mod tests {
    use super::accepted_age_label;
    use crate::project_home::ProjectHomeSection;
    use gpui::prelude::*;

    struct RecentlyDoneFocusHarness {
        shell: gpui::Entity<crate::shell::AppShell>,
        task: hull_core::TaskId,
        row_focus: Option<gpui::FocusHandle>,
        detail_focus: Option<gpui::FocusHandle>,
        header_focus: Option<gpui::FocusHandle>,
        main_content_focus: Option<gpui::FocusHandle>,
    }

    impl gpui::Render for RecentlyDoneFocusHarness {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            self.row_focus = Some(
                window
                    .use_keyed_state(
                        format!("project-home-recently-done-{:?}", self.task),
                        cx,
                        |_, cx| cx.focus_handle(),
                    )
                    .read(cx)
                    .clone(),
            );
            self.detail_focus = Some(
                window
                    .use_keyed_state("recently-done-back", cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone(),
            );
            self.header_focus = Some(
                window
                    .use_keyed_state("project-home-recently-done-toggle", cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone(),
            );
            self.main_content_focus = Some(
                window
                    .use_keyed_state("test-main-content-focus", cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone(),
            );
            let shell = self.shell.clone();
            let weak = shell.downgrade();
            let theme = crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false);
            let main_content_focus = self
                .main_content_focus
                .as_ref()
                .expect("main content focus handle")
                .clone();
            let content = shell.update(cx, |shell, cx| {
                super::project_home_recently_done(
                    shell
                        .project_home
                        .as_ref()
                        .expect("test Project Home model"),
                    &theme,
                    &weak,
                    &main_content_focus,
                    window,
                    cx,
                )
            });
            gpui::div()
                .size_full()
                .track_focus(&main_content_focus)
                .child(content)
        }
    }

    #[test]
    fn accepted_age_uses_readable_copy_for_subminute_items() {
        for seconds in [-1, 0, 59] {
            assert_eq!(accepted_age_label(seconds), "Accepted just now");
        }
        assert_eq!(accepted_age_label(60), "Accepted 1m ago");
    }

    #[allow(clippy::too_many_lines)]
    #[gpui::test]
    fn enter_opens_recently_done_and_back_restores_row_focus(test_cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use hull_core::{CommandId, EventCursor, ProjectId, TaskId, Timestamp};
        use hull_runtime::{
            ProjectRecentlyDoneItem, ProjectRecentlyDoneOutcomeKind, ProjectRecentlyDoneSnapshot,
        };

        test_cx.update(gpui_kit::init);
        let task = TaskId::new();
        let other_task = TaskId::new();
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let shell = cx.new(|cx| {
                crate::shell::AppShell::new(
                    window,
                    cx,
                    crate::launch::AppLaunch {
                        data_dir: None,
                        fixture: Some(crate::fixtures::fixture_snapshot(
                            crate::fixtures::AppScreen::NoSeats,
                        )),
                        capture_decision: None,
                        capture_answered: false,
                        capture_retry_proposal: false,
                        provider_usage_fixture: None,
                    },
                )
            });
            shell.update(cx, |shell, _| {
                let project = ProjectId::new();
                let selection =
                    crate::shell::runtime_data::ProjectSelection::new(project, CommandId::new());
                let mut home = crate::project_home::ProjectHomeModel::new(selection, "Hull");
                home.recently_done = ProjectHomeSection::Ready(ProjectRecentlyDoneSnapshot {
                    project,
                    items: vec![
                        ProjectRecentlyDoneItem {
                            task,
                            title: "Accepted work".to_owned(),
                            outcome_kind: ProjectRecentlyDoneOutcomeKind::Accepted,
                            accepted_outcome: "Outcome confirmed".to_owned(),
                            accepted_revision: 1,
                            accepted_at: Timestamp::now(),
                            completion: None,
                        },
                        ProjectRecentlyDoneItem {
                            task: other_task,
                            title: "Other accepted work".to_owned(),
                            outcome_kind: ProjectRecentlyDoneOutcomeKind::Accepted,
                            accepted_outcome: "Another outcome".to_owned(),
                            accepted_revision: 1,
                            accepted_at: Timestamp::now(),
                            completion: None,
                        },
                    ],
                    has_more: false,
                    work_cursor: EventCursor::ZERO,
                });
                home.recently_done_expanded = Some(true);
                shell.project_home = Some(home);
                shell.destination = super::super::AppDestination::ProjectHome;
            });
            RecentlyDoneFocusHarness {
                shell,
                task,
                row_focus: None,
                detail_focus: None,
                header_focus: None,
                main_content_focus: None,
            }
        });

        let (shell, row_focus, detail_focus, header_focus, main_content_focus) =
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let harness = harness.read(cx);
                let shell = harness.shell.clone();
                let row_focus = harness
                    .row_focus
                    .clone()
                    .expect("rendered row focus handle");
                let detail_focus = harness
                    .detail_focus
                    .clone()
                    .expect("rendered detail focus handle");
                let header_focus = harness
                    .header_focus
                    .clone()
                    .expect("rendered Recently done header focus handle");
                let main_content_focus = harness
                    .main_content_focus
                    .clone()
                    .expect("rendered main content focus handle");
                row_focus.focus(window, cx);
                assert!(row_focus.contains_focused(window, cx));
                (
                    shell,
                    row_focus,
                    detail_focus,
                    header_focus,
                    main_content_focus,
                )
            });

        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                shell
                    .read(cx)
                    .project_home
                    .as_ref()
                    .unwrap()
                    .opened_recently_done,
                Some(task)
            );
            assert!(detail_focus.contains_focused(window, cx));
        });

        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                shell
                    .read(cx)
                    .project_home
                    .as_ref()
                    .unwrap()
                    .opened_recently_done,
                None
            );
            assert!(row_focus.contains_focused(window, cx));
        });

        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert!(detail_focus.contains_focused(window, cx));
        });
        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.project_home.as_mut().unwrap().recently_done_expanded = Some(false);
                cx.notify();
            });
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert!(header_focus.contains_focused(window, cx));
        });

        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.project_home.as_mut().unwrap().recently_done_expanded = Some(true);
                cx.notify();
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            row_focus.focus(window, cx);
        });
        window.simulate_keystrokes("space");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                shell
                    .read(cx)
                    .project_home
                    .as_ref()
                    .unwrap()
                    .opened_recently_done,
                Some(task)
            );
            assert!(detail_focus.contains_focused(window, cx));
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                shell
                    .read(cx)
                    .project_home
                    .as_ref()
                    .unwrap()
                    .opened_recently_done,
                None
            );
            assert!(row_focus.contains_focused(window, cx));
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert!(detail_focus.contains_focused(window, cx));
        });
        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let ProjectHomeSection::Ready(snapshot) =
                    &mut shell.project_home.as_mut().unwrap().recently_done
                else {
                    panic!("test Recently done snapshot must be ready");
                };
                snapshot.items.retain(|item| item.task == other_task);
                cx.notify();
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(detail_focus.contains_focused(window, cx));
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                shell
                    .read(cx)
                    .project_home
                    .as_ref()
                    .unwrap()
                    .opened_recently_done,
                None
            );
            assert!(header_focus.contains_focused(window, cx));
        });

        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let ProjectHomeSection::Ready(snapshot) =
                    &mut shell.project_home.as_mut().unwrap().recently_done
                else {
                    panic!("test Recently done snapshot must be ready");
                };
                snapshot.items = vec![ProjectRecentlyDoneItem {
                    task,
                    title: "Accepted work".to_owned(),
                    outcome_kind: ProjectRecentlyDoneOutcomeKind::Accepted,
                    accepted_outcome: "Outcome confirmed".to_owned(),
                    accepted_revision: 1,
                    accepted_at: Timestamp::now(),
                    completion: None,
                }];
                shell.project_home.as_mut().unwrap().opened_recently_done = Some(task);
                cx.notify();
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            detail_focus.focus(window, cx);
        });
        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let ProjectHomeSection::Ready(snapshot) =
                    &mut shell.project_home.as_mut().unwrap().recently_done
                else {
                    panic!("test Recently done snapshot must be ready");
                };
                snapshot.items.clear();
                cx.notify();
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(detail_focus.is_focused(window));
        });
        window.simulate_keystrokes("enter");
        window.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            assert_eq!(
                shell
                    .read(cx)
                    .project_home
                    .as_ref()
                    .unwrap()
                    .opened_recently_done,
                None
            );
            assert!(main_content_focus.is_focused(window));
        });
    }
}
