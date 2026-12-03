use gpui::{
    Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, prelude::*, px,
};
use gpui_component::Disableable as _;
use std::{cell::Cell, rc::Rc};

use crate::toast_stack::{Notice, ToastWindowExt as _};

struct ToolsCatalogToast;

use super::SettingsView;
use crate::components::settings_section;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, META_SIZE, SETTINGS_ROW_META_LINE_HEIGHT, spacing,
};

const HEADING_SIZE: f32 = 16.0;
const LINE_HEIGHT: f32 = 20.0;
const COLUMN_WIDTH: f32 = 248.0;
const FILES_COLUMN_WIDTH: f32 = 240.0;
const CONTENT_WIDTH: f32 = 496.0;

impl SettingsView {
    pub(super) fn load_builtin_tools(&mut self, cx: &mut Context<Self>) {
        if self.builtin_tools_task.is_some() {
            return;
        }
        let Some(host) = self.runtime_data.clone() else {
            Self::schedule_tools_toast(cx);
            return;
        };
        self.builtin_tools_task = Some(cx.spawn(async move |this, cx| {
            let result = host.builtin_tool_names().await;
            this.update(cx, |view, cx| {
                view.builtin_tools_task = None;
                view.builtin_tools_failed = result.is_err().then(|| Rc::new(Cell::new(false)));
                match result {
                    Ok(names) => view.builtin_tools = Some(names),
                    Err(error) => tracing::warn!(%error, "built-in tools unavailable"),
                }
                Self::schedule_tools_toast(cx);
                cx.notify();
            })
            .ok();
        }));
        Self::schedule_tools_toast(cx);
        cx.notify();
    }

    pub(super) fn schedule_tools_toast(cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(view) = view.upgrade() {
                let handle = view.read(cx).window_handle;
                handle
                    .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| view.sync_tools_toast(window, cx));
                    })
                    .ok();
            }
        });
    }

    fn sync_tools_toast(&self, window: &Window, cx: &mut Context<Self>) {
        let Some(failure) = self.builtin_tools_failed.as_ref().filter(|failure| {
            self.visible
                && self.page == super::SettingsPage::Tools
                && self.builtin_tools_task.is_none()
                && !failure.get()
        }) else {
            window.remove_toast::<ToolsCatalogToast>(cx);
            return;
        };
        let view = cx.weak_entity();
        let dismiss_view = view.clone();
        let dismiss_failure = failure.clone();
        let failure = failure.clone();
        window.push_toast(
            Notice::error()
                .id::<ToolsCatalogToast>()
                .message("Couldn’t load built-in tools.")
                .persistent()
                .with_dismiss("dismiss-tools-catalog-error")
                .on_dismiss(move |window, cx| {
                    dismiss_view
                        .update(cx, |view, cx| {
                            if view
                                .builtin_tools_failed
                                .as_ref()
                                .is_some_and(|live| Rc::ptr_eq(live, &dismiss_failure))
                            {
                                dismiss_failure.set(true);
                                if view.visible
                                    && view.page == super::SettingsPage::Tools
                                    && window.last_input_was_keyboard()
                                {
                                    view.focus_page_entry(window, cx);
                                }
                                cx.notify();
                            }
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let view = view.clone();
                    let failure = failure.clone();
                    crate::theme::toast_retry("retry-tools-catalog").on_click(
                        move |_, window, cx| {
                            view.update(cx, |view, cx| {
                                if !failure.get() {
                                    view.retry_builtin_tools(&failure, window, cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    fn retry_builtin_tools(
        &mut self,
        failure: &Rc<Cell<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.visible
            || self.page != super::SettingsPage::Tools
            || self.builtin_tools_task.is_some()
            || !self
                .builtin_tools_failed
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, failure))
        {
            return;
        }
        failure.set(true);
        if window.last_input_was_keyboard() {
            self.focus_page_entry(window, cx);
        }
        self.load_builtin_tools(cx);
    }

    pub(super) fn render_tools(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let files_order = [
            "project.read_file",
            "project.write_file",
            "project.edit",
            "project.apply_patch",
            "project.grep",
            "project.glob",
            "project.list_dir",
            "shell",
            "skill",
            "github_skill_install",
            "add_mcp_server",
            "remove_mcp_server",
            "web_search",
            "web_fetch",
            "todo",
        ];
        let team_order = [
            "send_message",
            "project.ask_user",
            "answer_decision",
            "list_projects",
            "project.list_seats",
            "project.list_active_work",
            "project.read_task_result",
            "project.read_work_outcome",
            "project.create_seat",
            "project.rename_seat",
            "project.create_pod",
            "project.rename_pod",
            "project.set_seat_pod",
            "project.set_working_directory",
            "project.update_lead_seat_instructions",
            "project.create_mission",
            "project.list_missions",
            "project.create_slice",
            "project.create_routine",
            "project.create_own_routine",
            "project.list_own_routines",
            "project.cancel_own_routine",
            "project.complete_work",
            "project.cancel_work",
        ];
        let (mut files, mut team): (Vec<_>, Vec<_>) = self
            .builtin_tools
            .as_deref()
            .unwrap_or_default()
            .iter()
            .partition(|name| files_order.contains(&name.as_str()));
        files.sort_by_key(|name| files_order.iter().position(|item| *item == name.as_str()));
        team.sort_by_key(|name| {
            team_order
                .iter()
                .position(|item| *item == name.as_str())
                .unwrap_or(usize::MAX)
        });
        let column = |title: &'static str, width: f32, names: Vec<&String>| {
            crate::components::raised_surface(theme)
                .w(px(width))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .p(px(spacing::MD))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .children(names.into_iter().map(|name| {
                            div()
                                .text_size(px(META_SIZE))
                                .line_height(px(LINE_HEIGHT))
                                .whitespace_nowrap()
                                .text_color(theme.text)
                                .child(name.clone())
                        })),
                )
        };
        let content = div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(HEADING_SIZE))
                            .line_height(px(LINE_HEIGHT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Built-in tools"),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(
                                "Tools available to Hull and seats. Manage MCP servers in MCP settings.",
                            ),
                    ),
            )
            .when_some(self.builtin_tools_failed.as_ref().filter(|failure| {
                failure.get() && self.builtin_tools.is_none()
            }).cloned(), |content, failure| {
                let checking = self.builtin_tools_task.is_some();
                content.child(crate::components::action_button(
                    "retry-builtin-tools",
                    crate::components::ActionVariant::Outline,
                    crate::components::ActionSize::Default,
                )
                .self_start()
                .label(if checking { "Checking…" } else { "Retry loading tools" })
                .disabled(checking)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.retry_builtin_tools(&failure, window, cx);
                })))
            })
            .when(self.builtin_tools.is_some(), |content| {
                content.child(
                    div()
                        .w_full()
                        .max_w(px(CONTENT_WIDTH))
                        .flex()
                        .items_start()
                        .gap(px(spacing::XS))
                        .child(column("Files, shell and web", FILES_COLUMN_WIDTH, files))
                        .child(column("Hull and projects", COLUMN_WIDTH, team)),
                )
            });
        settings_section("Tools", "Explore Hull’s built-in tools.", None, content, cx)
            .relative()
            .left(px(
                if window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT) {
                    spacing::XS
                } else {
                    0.0
                },
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_view::SettingsPage;

    #[gpui::test]
    async fn tools_refresh_failure_retains_catalog_only_for_same_host(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, runtime, executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        let host = data.host_data();
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.page = SettingsPage::Tools;
            view.set_runtime_state(Some(host.clone()), false, cx);
            view
        });
        window
            .condition(&settings, |view, _| {
                view.builtin_tools
                    .as_ref()
                    .is_some_and(|names| !names.is_empty())
                    && view.builtin_tools_task.is_none()
            })
            .await;
        let loaded = window.update(|_, cx| settings.read(cx).builtin_tools.clone());
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
        drop(executor);
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.set_runtime_state(Some(host.clone()), false, cx);
            });
        });
        window
            .condition(&settings, |view, _| view.builtin_tools_failed.is_some())
            .await;
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                assert_eq!(view.builtin_tools, loaded);
                let failure = view.builtin_tools_failed.clone().unwrap();
                view.leave(cx);
                view.enter(cx);
                view.set_runtime_state(Some(host), false, cx);
                assert!(view.builtin_tools_task.is_none());
                assert!(Rc::ptr_eq(
                    &failure,
                    view.builtin_tools_failed.as_ref().unwrap()
                ));
                view.set_runtime_state(None, false, cx);
                assert!(view.builtin_tools.is_none());
                assert!(view.builtin_tools_failed.is_none());
            });
        });
    }

    #[gpui::test]
    async fn tools_error_toast_dismiss_leaves_a_manual_retry(test_cx: &mut gpui::TestAppContext) {
        let clock = test_cx.executor();
        clock.allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, runtime, executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
        drop(executor);
        let (_, window) = test_cx.add_window_view(move |window, cx| {
            let settings = cx.new(|cx| {
                let mut view = SettingsView::new(window, cx);
                view.page = SettingsPage::Tools;
                view.enter(cx);
                view.set_runtime_state(Some(data.host_data()), false, cx);
                view
            });
            let host = cx.new(|_| super::super::accessibility_tests::ShelfHost(settings));
            gpui_kit::base::Root::new(host, window, cx)
        });
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items
                    .iter()
                    .any(|item| item.label() == Some("Couldn’t load built-in tools."))
                    && items.iter().any(|item| item.label() == Some("Retry"))
            },
        )
        .await;
        for label in ["Dismiss", "Retry loading tools"] {
            let button = window.update(|window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.visible() && item.label() == Some(label))
                    .unwrap()
                    .bounds()
                    .center()
            });
            window.simulate_click(button, gpui::Modifiers::default());
            clock.advance_clock(std::time::Duration::from_secs(1));
            window.run_until_parked();
            crate::notification_test_support::wait_for_rendered_view(
                window,
                std::time::Duration::from_secs(5),
                |items| {
                    let error = items.iter().any(|item| {
                        item.visible() && item.label() == Some("Couldn’t load built-in tools.")
                    });
                    let fallback = items
                        .iter()
                        .any(|item| item.visible() && item.label() == Some("Retry loading tools"));
                    if label == "Dismiss" {
                        !error && fallback
                    } else {
                        error && !fallback
                    }
                },
            )
            .await;
        }
    }
}
