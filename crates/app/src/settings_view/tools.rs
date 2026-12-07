use gpui::{
    Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _,
    input::{Input, InputContentType, InputEvent, InputState},
};
use hull_runtime::WebSearchProvider;
use std::{cell::Cell, rc::Rc};

use crate::toast_stack::{Notice, ToastWindowExt as _};

struct ToolsCatalogToast;
struct WebSearchToast;

pub(super) struct WebSearchRow {
    provider: WebSearchProvider,
    input: gpui::Entity<InputState>,
    saved: bool,
    unavailable: bool,
    saving: bool,
}

pub(super) fn web_search_rows(
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<WebSearchRow> {
    WebSearchProvider::ALL
        .into_iter()
        .enumerate()
        .map(|(index, provider)| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Paste API key")
                    .masked(true)
            });
            cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.save_web_search_key(index, true, window, cx);
                }
            })
            .detach();
            WebSearchRow {
                provider,
                input,
                saved: false,
                unavailable: false,
                saving: false,
            }
        })
        .collect()
}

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
    pub(super) fn refresh_web_search_status(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.runtime_data.as_ref().and_then(|data| data.data_dir()) else {
            self.web_search_task = None;
            return;
        };
        let dir = dir.to_path_buf();
        self.web_search_task = Some(cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move {
                    WebSearchProvider::ALL
                        .map(|provider| hull_runtime::web_search_key_saved(&dir, provider))
                })
                .await;
            this.update(cx, |view, cx| {
                for (row, saved) in view.web_search_keys.iter_mut().zip(saved) {
                    (row.saved, row.unavailable) = match saved {
                        Ok(saved) => (saved, false),
                        Err(error) => {
                            tracing::warn!(%error, provider = row.provider.label(), "could not read web search credential");
                            (false, true)
                        }
                    };
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Saves the pasted key (`save`) or removes the saved one, off the main thread.
    fn save_web_search_key(
        &mut self,
        index: usize,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = self
            .runtime_data
            .as_ref()
            .and_then(|data| data.data_dir())
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        let Some(row) = self.web_search_keys.get_mut(index) else {
            return;
        };
        let key = row.input.read(cx).value().trim().to_owned();
        if row.saving || (save && key.is_empty()) {
            return;
        }
        row.saving = true;
        let (provider, input) = (row.provider, row.input.clone());
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    hull_runtime::save_web_search_key(&dir, provider, save.then_some(key.as_str()))
                })
                .await;
            this.update(cx, |view, cx| {
                if let Some(row) = view.web_search_keys.get_mut(index) {
                    row.saving = false;
                    if result.is_ok() {
                        row.saved = save;
                        row.unavailable = false;
                    }
                }
                cx.notify();
            })
            .ok();
            window_handle
                .update(cx, |_, window, cx| match &result {
                    Ok(()) => {
                        if save {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "web search key not saved");
                        window.push_toast(
                            Notice::error()
                                .id::<WebSearchToast>()
                                .message(format!(
                                    "Couldn’t {} the {} key.",
                                    if save { "save" } else { "remove" },
                                    provider.name()
                                ))
                                .with_dismiss("dismiss-web-search-error"),
                            cx,
                        );
                    }
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_web_search(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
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
                            .child("Web search"),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Uses the model’s own search first, then any key you add, then Firecrawl’s free keyless tier."),
                    ),
            )
            .children(self.web_search_keys.iter().enumerate().map(|(index, row)| {
                let label = row.provider.label();
                let busy = row.saving || self.runtime_data.is_none();
                div()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .w(px(72.0))
                            .flex_shrink_0()
                            .text_size(px(BODY_SIZE))
                            .child(row.provider.name()),
                    )
                    .child(
                        div()
                            .w(px(56.0))
                            .flex_shrink_0()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(if row.unavailable {
                                "Key unavailable"
                            } else if row.saved {
                                "Key saved"
                            } else {
                                "No saved key"
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(
                        crate::components::text_input_state(
                            Input::new(&row.input)
                                .w_full()
                                .aria_label(format!("{label} API key"))
                                .content_type(InputContentType::Password),
                            busy,
                            false,
                            cx,
                        ),
                    ))
                    .child(
                        crate::components::action_button(
                            gpui::SharedString::from(format!("save-web-search-{label}")),
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Default,
                        )
                        .label("Save")
                        .disabled(busy)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.save_web_search_key(index, true, window, cx);
                        })),
                    )
                    .when(row.saved, |line| {
                        line.child(
                            crate::components::action_button(
                                gpui::SharedString::from(format!("remove-web-search-{label}")),
                                crate::components::ActionVariant::Quiet,
                                crate::components::ActionSize::Default,
                            )
                            .label("Remove")
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.save_web_search_key(index, false, window, cx);
                            })),
                        )
                    })
            }))
    }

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
            "mcp_servers",
            "web_search",
            "web_fetch",
            "code_mode",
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
                    crate::components::ActionVariant::Default,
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
        let content = div()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(content)
            .child(self.render_web_search(cx));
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
    async fn saving_and_removing_a_web_search_key_updates_its_status(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (root, runtime, executor, data) =
            crate::runtime_data::test_support::routed_question_runtime_fixture();
        let data = crate::runtime_data::RuntimeProjectData::for_test_with_data_dir(
            runtime.clone(),
            executor.handle().clone(),
            data.project(),
            "Test project",
            root.path().to_path_buf(),
        );
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.page = SettingsPage::Tools;
            view.set_runtime_state(Some(data.host_data()), false, cx);
            view
        });
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.web_search_keys[0]
                    .input
                    .update(cx, |input, cx| input.set_value("secret-key", window, cx));
                view.save_web_search_key(0, true, window, cx);
            });
        });
        window
            .condition(&settings, |view, _| view.web_search_keys[0].saved)
            .await;
        assert!(
            hull_runtime::web_search_key_saved(root.path(), WebSearchProvider::Firecrawl).unwrap()
        );
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.save_web_search_key(0, false, window, cx)
            });
        });
        window
            .condition(&settings, |view, _| !view.web_search_keys[0].saved)
            .await;
    }
}
