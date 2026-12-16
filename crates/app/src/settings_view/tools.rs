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
    ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, SETTINGS_ROW_META_LINE_HEIGHT,
    SETTINGS_ROW_TEXT_GAP, spacing,
};

const ROW_MIN_HEIGHT: f32 = 52.0;
const KEY_INPUT_WIDTH: f32 = 220.0;

/// Built-in tools by group, in display order: runtime name, title, one-line summary.
/// ponytail: a tool missing here still shows, under Other, by its runtime name.
/// Runtime name, title, one-line summary.
type ToolEntry = (&'static str, &'static str, &'static str);

const TOOL_GROUPS: [(&str, &[ToolEntry]); 5] = [
    (
        "Files and shell",
        &[
            (
                "project.read_file",
                "Read file",
                "Read a project file, or one page of a large one.",
            ),
            (
                "project.write_file",
                "Write file",
                "Create a file or replace its contents.",
            ),
            (
                "project.edit",
                "Edit file",
                "Replace exact text in a file it has read.",
            ),
            (
                "project.apply_patch",
                "Apply patch",
                "Change several files in one patch.",
            ),
            (
                "project.claim_file",
                "Claim file",
                "Mark a shared file as being edited so other seats see who has it.",
            ),
            (
                "project.grep",
                "Search file contents",
                "Find text or patterns across project files.",
            ),
            (
                "project.glob",
                "Find files",
                "List files whose paths match a pattern.",
            ),
            (
                "project.list_dir",
                "List folder",
                "Show what a folder contains.",
            ),
            (
                "shell",
                "Shell",
                "Run a command in the seat’s working folder.",
            ),
        ],
    ),
    (
        "Web",
        &[
            (
                "web_search",
                "Web search",
                "Search the web with the model’s own search or your keys.",
            ),
            ("web_fetch", "Fetch page", "Read a web page as text."),
        ],
    ),
    (
        "Skills, MCP and memory",
        &[
            (
                "skill",
                "Use skill",
                "Load a skill’s instructions when a task calls for it.",
            ),
            (
                "github_skill_install",
                "Install skill from GitHub",
                "Add a skill from a GitHub repository. Turned on in Skills.",
            ),
            (
                "mcp_servers",
                "Manage MCP servers",
                "Add, change or remove the MCP servers every seat shares.",
            ),
            (
                "code_mode",
                "Code mode",
                "Call and chain MCP tools from a short script.",
            ),
            (
                "todo",
                "To-do list",
                "Keep a checklist for the current task.",
            ),
            (
                "search_chat_history",
                "Search chat history",
                "Find past messages, including cleared history.",
            ),
        ],
    ),
    (
        "Team",
        &[
            (
                "send_message",
                "Send message",
                "Message another seat or a project lead.",
            ),
            (
                "project.ask_user",
                "Ask you",
                "Ask you a question and wait for your answer.",
            ),
            (
                "answer_decision",
                "Answer for you",
                "Make an ordinary decision for you while you’re Away.",
            ),
            (
                "list_projects",
                "List projects",
                "See your projects and their leads.",
            ),
            (
                "add_project",
                "Add project",
                "Add a folder as a project with its lead.",
            ),
            (
                "project.list_seats",
                "List seats",
                "See the seats in a project.",
            ),
            (
                "project.create_seat",
                "Add seat",
                "Create a seat with a role and first instructions.",
            ),
            (
                "project.rename_seat",
                "Rename seat",
                "Give a seat a new name.",
            ),
            (
                "project.seat_role_prompt",
                "Seat instructions",
                "Read or change how a seat always works.",
            ),
            (
                "project.remove_seat",
                "Remove seat",
                "Take an idle seat off the team.",
            ),
            (
                "project.create_pod",
                "Add pod",
                "Create a pod to group seats.",
            ),
            ("project.rename_pod", "Rename pod", "Give a pod a new name."),
            (
                "project.set_seat_pod",
                "Move seat",
                "Put a seat in a pod or take it out.",
            ),
            (
                "project.set_working_directory",
                "Set working folder",
                "Choose the project folder a seat works in.",
            ),
            (
                "project.update_lead_seat_instructions",
                "Update own instructions",
                "Rewrite the seat’s standing instruction file.",
            ),
        ],
    ),
    (
        "Work and routines",
        &[
            (
                "project.list_active_work",
                "Active work",
                "See what each seat is working on.",
            ),
            (
                "project.read_task_result",
                "Read task result",
                "Read the latest result of a task.",
            ),
            (
                "project.read_work_outcome",
                "Read work outcome",
                "Read how a piece of work ended.",
            ),
            (
                "project.create_mission",
                "Start mission",
                "Set a larger goal for the team.",
            ),
            (
                "project.list_missions",
                "List missions",
                "See the project’s missions.",
            ),
            (
                "project.create_slice",
                "Assign slice",
                "Hand part of a mission to a seat.",
            ),
            (
                "project.create_routine",
                "Add routine",
                "Schedule one-off or repeating work for a seat.",
            ),
            (
                "project.create_own_routine",
                "Add own routine",
                "Schedule one-off or repeating work for itself.",
            ),
            (
                "project.list_own_routines",
                "List own routines",
                "See the routines it has scheduled.",
            ),
            (
                "project.cancel_own_routine",
                "Cancel own routine",
                "Stop a routine it scheduled.",
            ),
            (
                "project.complete_work",
                "Complete work",
                "Close a task with its result.",
            ),
            (
                "project.cancel_work",
                "Cancel work",
                "Record a whole task as canceled, with a reason.",
            ),
        ],
    ),
];

pub(super) fn tool_group(
    title: &'static str,
    rows: Vec<(String, &'static str)>,
    cx: &gpui::App,
) -> gpui::Div {
    settings_group(
        title,
        rows.into_iter()
            .map(|(title, summary)| settings_row(title, summary, cx)),
        cx,
    )
}

/// A small muted heading over a list of settings rows.
pub(super) fn settings_group(
    title: impl IntoElement,
    rows: impl IntoIterator<Item = gpui::Div>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .pb(px(spacing::XXS))
                .text_size(px(META_SIZE))
                .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(title),
        )
        .children(rows)
}

/// One settings list row: a title over a muted line, with optional trailing controls.
pub(super) fn settings_row(
    title: impl IntoElement,
    meta: impl IntoElement,
    cx: &gpui::App,
) -> gpui::Div {
    settings_row_shell(ROW_MIN_HEIGHT, cx).child(
        settings_row_stack()
            .child(settings_row_title(title, cx))
            .child(settings_row_meta(meta, cx)),
    )
}

/// The bordered row every two-line settings row sits in; controls go after its text stack.
pub(super) fn settings_row_shell(min_height: f32, cx: &gpui::App) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .min_h(px(min_height))
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .py(px(spacing::XS))
        .border_b_1()
        .border_color(cx.hull_theme().border)
}

/// The column holding a row's title and its muted line.
pub(super) fn settings_row_stack() -> gpui::Div {
    div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(SETTINGS_ROW_TEXT_GAP))
}

pub(super) fn settings_row_title(title: impl IntoElement, cx: &gpui::App) -> gpui::Div {
    div()
        .text_size(px(BODY_SIZE))
        .line_height(px(BODY_LINE_HEIGHT))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(cx.hull_theme().text)
        .child(title)
}

pub(super) fn settings_row_meta(meta: impl IntoElement, cx: &gpui::App) -> gpui::Div {
    div()
        .text_size(px(META_SIZE))
        .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
        .text_color(cx.hull_theme().text_muted)
        .child(meta)
}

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
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(crate::components::section_heading("Web search keys", None, cx))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Hull tries the model’s own search first, then each provider with a key in this order, then Firecrawl’s free tier."),
                    ),
            )
            .child(div().w_full().flex().flex_col().children(
                self.web_search_keys.iter().enumerate().map(|(index, row)| {
                    let label = row.provider.label();
                    let name = row.provider.name();
                    let busy = row.saving || self.runtime_data.is_none();
                    let status = if row.unavailable {
                        "Couldn’t read the saved key"
                    } else if row.saved {
                        "Key saved"
                    } else {
                        "No key"
                    };
                    let row_element = settings_row(name, status, cx);
                    if row.saved {
                        return row_element.child(
                            crate::components::action_button(
                                gpui::SharedString::from(format!("remove-web-search-{label}")),
                                crate::components::ActionVariant::Default,
                                crate::components::ActionSize::Small,
                            )
                            .label("Remove")
                            .flex_shrink_0()
                            .accessibility_label(format!("Remove {name} key"))
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.save_web_search_key(index, false, window, cx);
                            })),
                        );
                    }
                    row_element
                        .child(div().w(px(KEY_INPUT_WIDTH)).flex_shrink_0().child(
                            crate::components::text_input_state(
                                Input::new(&row.input)
                                    .w_full()
                                    .aria_label(format!("{name} API key"))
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
                                crate::components::ActionSize::Small,
                            )
                            .label("Save")
                            .flex_shrink_0()
                            .accessibility_label(format!("Save {name} key"))
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.save_web_search_key(index, true, window, cx);
                            })),
                        )
                }),
            ))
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
                    crate::components::toast_retry("retry-tools-catalog").on_click(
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
        let names = self.builtin_tools.as_deref().unwrap_or_default();
        let mut groups = TOOL_GROUPS
            .iter()
            .map(|(title, tools)| {
                let rows = tools
                    .iter()
                    .filter(|(name, ..)| names.iter().any(|item| item == name))
                    .map(|(_, title, summary)| ((*title).to_owned(), *summary))
                    .collect::<Vec<_>>();
                (*title, rows)
            })
            .collect::<Vec<_>>();
        let other = names
            .iter()
            .filter(|name| {
                !TOOL_GROUPS
                    .iter()
                    .any(|(_, tools)| tools.iter().any(|(known, ..)| known == name))
            })
            .map(|name| (name.clone(), "Built-in tool."))
            .collect::<Vec<_>>();
        groups.push(("Other", other));
        let theme = cx.hull_theme();
        let builtin = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(crate::components::section_heading(
                        "Built-in tools",
                        None,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Every seat can use these. Add more with MCP servers."),
                    ),
            )
            .when_some(
                self.builtin_tools_failed
                    .as_ref()
                    .filter(|failure| failure.get() && self.builtin_tools.is_none())
                    .cloned(),
                |content, failure| {
                    let checking = self.builtin_tools_task.is_some();
                    content.child(
                        crate::components::action_button(
                            "retry-builtin-tools",
                            crate::components::ActionVariant::Default,
                            crate::components::ActionSize::Default,
                        )
                        .self_start()
                        .label(if checking {
                            "Checking…"
                        } else {
                            "Retry loading tools"
                        })
                        .disabled(checking)
                        .on_click(cx.listener(
                            move |view, _, window, cx| {
                                view.retry_builtin_tools(&failure, window, cx);
                            },
                        )),
                    )
                },
            )
            .when(
                self.builtin_tools.is_none() && self.builtin_tools_task.is_some(),
                |content| {
                    content.child(crate::components::loading_status(
                        "builtin-tools-loading",
                        "Reading built-in tools…",
                        cx,
                    ))
                },
            )
            .children(
                groups
                    .into_iter()
                    .filter(|(_, rows)| !rows.is_empty())
                    .map(|(title, rows)| tool_group(title, rows, cx)),
            );
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(self.render_web_search(cx))
            .child(builtin);
        settings_section(
            "Tools",
            "Web search keys and the built-in tools every seat can use.",
            None,
            content,
            cx,
        )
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
