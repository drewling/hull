use super::*;
use crate::format::relative_age;
use crate::hull_row::keyboard_focus_ring;
use gpui_component::FocusableExt;
use hull_runtime::ProjectRecentlyDoneItem;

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

    if model.opened_recently_done.is_some() {
        let return_focus = detail_return_focus(
            model,
            collapsed,
            &focus_handles,
            &header_focus,
            main_content_focus,
        );
        return super::project_recently_done_detail::recently_done_detail(
            model,
            return_focus,
            &detail_focus,
            theme,
            shell,
        )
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

fn detail_return_focus<'a>(
    model: &ProjectHomeModel,
    collapsed: bool,
    focus_handles: &'a [gpui::FocusHandle],
    header_focus: &'a gpui::FocusHandle,
    main_content_focus: &'a gpui::FocusHandle,
) -> &'a gpui::FocusHandle {
    let item_is_listed =
        model
            .opened_recently_done
            .as_ref()
            .is_some_and(|item| match &model.recently_done {
                ProjectHomeSection::Ready(snapshot) => {
                    snapshot.items.iter().any(|listed| listed == item)
                }
                _ => false,
            });
    if collapsed && item_is_listed {
        header_focus
    } else if !item_is_listed {
        main_content_focus
    } else {
        focus_handles
            .get(
                model
                    .opened_recently_done_index
                    .min(focus_handles.len().saturating_sub(1)),
            )
            .unwrap_or(main_content_focus)
    }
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
    let outcome = if item.accepted_outcome.trim().is_empty() {
        "No outcome description recorded".to_owned()
    } else {
        item.accepted_outcome.clone()
    };
    let age_seconds = chrono::Utc::now()
        .signed_duration_since(item.accepted_at.as_utc())
        .num_seconds();
    let accepted_age = accepted_age_label(age_seconds);
    let opened_item_key = item.clone();
    let opened_item_click = item.clone();
    let focus_handle = focus.rows[index].clone();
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
                    open_recently_done_item(
                        &weak,
                        opened_item_key.clone(),
                        index,
                        &detail_focus_key,
                        window,
                        cx,
                    );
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
                    open_recently_done_item(
                        &weak_click,
                        opened_item_click.clone(),
                        index,
                        &detail_focus_click,
                        window,
                        cx,
                    );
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
    item: ProjectRecentlyDoneItem,
    index: usize,
    detail_focus: &gpui::FocusHandle,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let detail_focus = detail_focus.clone();
    let _ = shell.update(cx, |shell, cx| {
        if let Some(home) = shell.project_home.as_mut() {
            home.opened_recently_done = Some(item);
            home.opened_recently_done_index = index;
            home.recently_done_detail = Some(ProjectHomeSection::Loading);
            home.recently_done_detail_refreshing = false;
        }
        super::project_recently_done_detail::start_load(shell, cx);
        cx.notify();
        cx.on_next_frame(window, move |_, window, cx| {
            detail_focus.focus(window, cx);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::accepted_age_label;
    use crate::project_home::ProjectHomeSection;
    use gpui::prelude::*;

    struct AppShellFocusHarness {
        shell: gpui::Entity<crate::shell::AppShell>,
    }

    impl gpui::Render for AppShellFocusHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div().size_full().child(self.shell.clone())
        }
    }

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
        use hull_runtime::{ProjectRecentlyDoneItem, ProjectRecentlyDoneSnapshot};

        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| {
            cx.set_global(crate::keymap::KeymapState::with_path(
                std::path::PathBuf::new(),
            ));
        });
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
                            accepted_outcome: "Outcome confirmed".to_owned(),
                            accepted_revision: 1,
                            accepted_at: Timestamp::now(),
                            completion: None,
                        },
                        ProjectRecentlyDoneItem {
                            task: other_task,
                            title: "Other accepted work".to_owned(),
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
                    .opened_recently_done
                    .as_ref()
                    .map(|item| item.task),
                Some(task)
            );
            assert!(detail_focus.contains_focused(window, cx));
        });

        window.simulate_keystrokes("secondary-[");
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
            assert!(main_content_focus.contains_focused(window, cx));
        });

        window.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let selected = {
                    let ProjectHomeSection::Ready(snapshot) =
                        &mut shell.project_home.as_mut().unwrap().recently_done
                    else {
                        panic!("test Recently done snapshot must be ready");
                    };
                    snapshot.items = vec![ProjectRecentlyDoneItem {
                        task,
                        title: "Accepted work".to_owned(),
                        accepted_outcome: "Outcome confirmed".to_owned(),
                        accepted_revision: 1,
                        accepted_at: Timestamp::now(),
                        completion: None,
                    }];
                    snapshot.items[0].clone()
                };
                shell.project_home.as_mut().unwrap().opened_recently_done = Some(selected);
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

    #[allow(
        clippy::too_many_lines,
        reason = "Keeps mounted focus, keyboard activation, and retry-state assertions together."
    )]
    #[gpui::test]
    fn retry_keyboard_activation_keeps_recently_done_detail_open(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{KeyDownEvent, KeyUpEvent, Keystroke};
        use hull_core::{CommandId, EventCursor, ProjectId, TaskId, Timestamp};
        use hull_runtime::{ProjectRecentlyDoneItem, ProjectRecentlyDoneSnapshot};

        test_cx.update(gpui_kit::init);
        let project = ProjectId::new();
        let task = TaskId::new();
        let item = ProjectRecentlyDoneItem {
            task,
            title: "Accepted work".to_owned(),
            accepted_outcome: "Outcome confirmed".to_owned(),
            accepted_revision: 1,
            accepted_at: Timestamp::now(),
            completion: None,
        };
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
        let (harness, window) = test_cx.add_window_view(move |window, cx| {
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
                let selection =
                    crate::shell::runtime_data::ProjectSelection::new(project, CommandId::new());
                let mut home = crate::project_home::ProjectHomeModel::new(selection, "Hull");
                home.recently_done = ProjectHomeSection::Ready(ProjectRecentlyDoneSnapshot {
                    project,
                    items: vec![item.clone()],
                    has_more: false,
                    work_cursor: EventCursor::ZERO,
                });
                home.opened_recently_done = Some(item);
                home.recently_done_detail = Some(ProjectHomeSection::Failed(
                    crate::shell::runtime_data::ProjectLoadError::ExecutorStopped,
                ));
                shell.project_home = Some(home);
                shell.destination = super::super::AppDestination::ProjectHome;
            });
            AppShellFocusHarness { shell }
        });
        window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.run_until_parked();
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.main_content_focus.focus(window, cx);
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        let shell = window.update(|_, cx| harness.read(cx).shell.clone());
        let focused_control = (0..16)
            .find_map(|_| {
                window.simulate_keystrokes("tab");
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.simulate_next_frame(cx);
                    window.draw(cx).clear(cx);
                });
                window.update(|window, cx| {
                    let retry_is_focused = gpui_kit::base::test_support::snapshots(window)
                        .into_iter()
                        .any(|snapshot| {
                            snapshot.label() == Some("Retry")
                                && snapshot.role() == Some(gpui::Role::Button)
                                && snapshot.focused() == Some(true)
                        });
                    let shell = harness.read(cx).shell.read(cx);
                    (retry_is_focused && shell.main_content_focus.contains_focused(window, cx))
                        .then(|| window.focused(cx))
                        .flatten()
                })
            })
            .expect("Tab reaches the genuinely focused Retry action within Project Home");

        for key in ["enter", "space"] {
            let previous_epoch =
                window.update(|_, cx| shell.read(cx).recently_done_detail_request_epoch);
            let keystroke = Keystroke::parse(key).expect("valid keyboard activation key");
            window.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(KeyUpEvent { keystroke });
            window.run_until_parked();
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
                let shell_state = shell.read(cx);
                let home = shell_state
                    .project_home
                    .as_ref()
                    .expect("Project Home remains mounted");
                assert_eq!(
                    home.opened_recently_done.as_ref().map(|opened| opened.task),
                    Some(task),
                    "{key} activates Retry without dismissing the detail"
                );
                assert_eq!(
                    shell_state.recently_done_detail_request_epoch,
                    previous_epoch.wrapping_add(1),
                    "{key} attempts to load the saved work record"
                );
                assert_eq!(window.focused(cx).as_ref(), Some(&focused_control));
            });
        }
    }
}
