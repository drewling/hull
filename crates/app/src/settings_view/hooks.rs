//! The Hooks page: the hooks Hull loads for one project, read again each time it shows.

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Disableable as _, tooltip::Tooltip};
use hull_core::ProjectId;
use hull_runtime::{HookEvent, HookHandler, HookIssue, HookSource, ProjectHooks};
use std::io::{ErrorKind, Write as _};
use std::path::PathBuf;

use super::SettingsView;
use super::pages::SettingsPage;
use crate::components::{
    ActionSize, ActionVariant, action_button, empty_state, loading_status, select_trigger,
    settings_group, settings_page, settings_row, settings_section,
};
use crate::format::without_control_and_bidi;
use crate::theme::{ActiveHullTheme as _, spacing};
use crate::toast_stack::{Notice, ToastWindowExt as _};

const PROJECT_SELECT_WIDTH: f32 = 220.0;

/// A new hooks.json: an empty list to add the first command to.
const HOOKS_TEMPLATE: &str = "{\n  \"hooks\": {\n    \"PreToolUse\": []\n  }\n}\n";

/// The file's name and whose it is.
fn source_label(source: HookSource) -> &'static str {
    match source {
        HookSource::UserHooks => "hooks.json (user)",
        HookSource::UserClaudeSettings => "~/.claude/settings.json (user)",
        HookSource::ProjectHooks => "hooks.json (project)",
        HookSource::ProjectClaudeSettings => ".claude/settings.json (project)",
        HookSource::ProjectLocalClaudeSettings => ".claude/settings.local.json (project)",
    }
}

/// When a hook runs, in words.
fn when_text(event: HookEvent) -> &'static str {
    match event {
        HookEvent::SessionStart => "When a seat starts",
        HookEvent::UserPromptSubmit => "When a seat gets a message",
        HookEvent::PreToolUse => "Before a seat uses a tool",
        HookEvent::PostToolUse => "After a seat uses a tool",
        HookEvent::PreCompact => "Before a long chat is shortened",
        HookEvent::Stop => "When a seat finishes",
    }
}

fn issue_text(issue: HookIssue) -> String {
    match issue {
        HookIssue::InvalidJson => {
            "Isn’t valid JSON, so none of its hooks are loaded. Fix the file before the next run."
                .to_owned()
        }
        HookIssue::Unreadable => "Hull couldn’t read this file.".to_owned(),
        HookIssue::NoHooksObject => "Has no “hooks” section.".to_owned(),
        HookIssue::Entry(message) => {
            let mut chars = message.chars();
            chars
                .next()
                .map_or_default(|first| format!("{}{}.", first.to_uppercase(), chars.as_str()))
        }
    }
}

impl SettingsView {
    /// The project the page reads: the one chosen here, else the last one opened.
    pub(super) fn hooks_project(&self) -> Option<&(ProjectId, String)> {
        let find = |id: Option<ProjectId>| {
            id.and_then(|id| self.projects.iter().find(|(project, _)| *project == id))
        };
        find(self.hooks_choice)
            .or_else(|| find(self.selected_project))
            .or_else(|| self.projects.first())
    }

    /// Reads the hooks again while the page is on screen, since Hull rereads the files before each run.
    pub(super) fn reload_hooks(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.page != SettingsPage::Hooks {
            return;
        }
        let project = self.hooks_project().map(|(id, _)| *id);
        let (Some(data), Some(project)) = (self.runtime_data.clone(), project) else {
            self.hooks_task = None;
            self.hooks = None;
            return;
        };
        self.hooks_task = Some(cx.spawn(async move |this, cx| {
            let result = data.project_hooks(project).await;
            // The view may already be closed.
            this.update(cx, |view, cx| {
                view.hooks_task = None;
                if let Err(error) = &result {
                    tracing::warn!(%error, "hooks unavailable");
                }
                view.hooks = Some(result);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_project_select(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (selected, name) = self.hooks_project()?.clone();
        let projects = self.projects.clone();
        let weak = cx.weak_entity();
        let select = select_trigger("hooks-project", false, cx)
            .label(name.clone())
            .w(px(PROJECT_SELECT_WIDTH))
            .accessibility_label(format!("Project: {name}"))
            .dropdown_menu(move |menu, _, _| {
                projects.iter().fold(
                    menu.min_w(px(PROJECT_SELECT_WIDTH)),
                    |menu, (project, name)| {
                        let (weak, project) = (weak.clone(), *project);
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(project == selected)
                                .on_click(move |_, _, cx| {
                                    weak.update(cx, |view, cx| {
                                        view.hooks_choice = Some(project);
                                        view.hooks = None;
                                        view.reload_hooks(cx);
                                    })
                                    .ok();
                                }),
                        )
                    },
                )
            });
        Some(select.into_any_element())
    }

    /// Opens the project's hooks.json, creating it if missing. It never replaces a file.
    fn add_hook(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let created = cx
                .background_spawn(async move {
                    match std::fs::File::create_new(&target) {
                        Ok(mut file) => file.write_all(HOOKS_TEMPLATE.as_bytes()),
                        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
                        Err(error) => Err(error),
                    }
                })
                .await;
            window_handle
                .update(cx, |_, window, cx| match created {
                    Ok(()) => crate::transcript::links::open_external_file(path, window, cx),
                    Err(error) => {
                        tracing::warn!(%error, "hooks.json not created");
                        window
                            .push_toast(Notice::error().message("Couldn’t create hooks.json."), cx);
                    }
                })
                .ok();
            this.update(cx, |view, cx| view.reload_hooks(cx)).ok();
        })
        .detach();
    }

    pub(super) fn render_hooks(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let project = self.hooks_project();
        let content = match (project, &self.hooks) {
            (None, _) => no_project(cx).into_any_element(),
            (Some(_), Some(Ok(hooks))) => self.render_loaded_hooks(hooks, cx),
            (Some(_), Some(Err(error))) => {
                let checking = self.hooks_task.is_some();
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_color(cx.hull_theme().status_error)
                            .child(error.clone()),
                    )
                    .child(
                        action_button("retry-hooks", ActionVariant::Default, ActionSize::Default)
                            .label(if checking { "Checking…" } else { "Retry" })
                            .disabled(checking)
                            .on_click(cx.listener(|view, _, _, cx| view.reload_hooks(cx))),
                    )
                    .into_any_element()
            }
            (Some(_), None) => {
                loading_status("hooks-loading", "Reading hooks…", cx).into_any_element()
            }
        };
        settings_page(
            "Hooks",
            "Run your own commands when a seat starts, uses a tool or finishes.",
            self.render_project_select(cx),
            cx,
        )
        .child(content)
        .into_any_element()
    }

    fn render_loaded_hooks(
        &self,
        hooks: &ProjectHooks,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let path_of = |source: HookSource| {
            hooks
                .files
                .iter()
                .find(|file| file.source == source)
                .map(|file| file.path.clone())
        };
        let mono = cx.theme().mono_font_family.clone();
        let mut groups = Vec::new();
        if !hooks.diagnostics.is_empty() {
            let rows = hooks
                .diagnostics
                .iter()
                .enumerate()
                .map(|(index, diagnostic)| {
                    // One Open button per file.
                    let repeated = hooks.diagnostics[..index]
                        .iter()
                        .any(|earlier| earlier.source == diagnostic.source);
                    with_open(
                        settings_row(
                            source_label(diagnostic.source),
                            Some(
                                div()
                                    .text_color(theme.status_error)
                                    .child(issue_text(diagnostic.issue)),
                            ),
                            cx,
                        ),
                        format!("hook-problem-{index}"),
                        diagnostic.source,
                        path_of(diagnostic.source).filter(|_| !repeated),
                    )
                });
            groups.push(
                settings_section(
                    "Needs attention",
                    None,
                    settings_group(cx).children(rows),
                    cx,
                )
                .into_any_element(),
            );
        }
        let add = path_of(HookSource::ProjectHooks).map(|path| {
            let variant = if hooks.handlers.is_empty() {
                ActionVariant::Primary
            } else {
                ActionVariant::Default
            };
            action_button("add-hook", variant, ActionSize::Default)
                .label("Add a hook")
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.add_hook(path.clone(), window, cx);
                }))
        });
        if hooks.handlers.is_empty() {
            groups.push(
                empty_state(
                    gpui_kit::assets::IconName::Webhook,
                    "No hooks yet",
                    "A hook is a command in a project’s hooks.json.",
                    cx,
                )
                .children(add.map(|add| div().pt(px(spacing::XXS)).child(add)))
                .into_any_element(),
            );
        } else {
            let mut handlers = hooks.handlers.iter().collect::<Vec<_>>();
            handlers.sort_by_key(|handler| handler.event);
            let rows = handlers.into_iter().enumerate().map(|(index, handler)| {
                let row = hook_row(index, handler, hooks.disabled_by, mono.clone(), cx);
                with_open(
                    row,
                    format!("hook-open-{index}"),
                    handler.source,
                    path_of(handler.source),
                )
            });
            let group = settings_group(cx).children(rows);
            // A page's only group needs no heading.
            let group = if groups.is_empty() {
                group.into_any_element()
            } else {
                settings_section("Hooks", None, group, cx).into_any_element()
            };
            groups.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::XS))
                    .child(group)
                    .children(add)
                    .into_any_element(),
            );
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .children(groups)
            .into_any_element()
    }
}

/// One hook: when it runs, its command, then what narrows it and where it is written.
fn hook_row(
    index: usize,
    handler: &HookHandler,
    disabled_by: Option<HookSource>,
    mono: gpui::SharedString,
    cx: &gpui::App,
) -> gpui::Div {
    let never_runs = handler.never_runs().map(without_control_and_bidi);
    let matcher = handler
        .matcher
        .as_deref()
        .map(without_control_and_bidi)
        .filter(|matcher| matcher != "*");
    let mut meta = Vec::new();
    meta.extend(
        matcher
            .as_ref()
            .filter(|_| never_runs.is_none())
            .map(|matcher| format!("Only {matcher}")),
    );
    meta.extend(
        handler
            .condition
            .as_deref()
            .filter(|_| never_runs.is_none())
            .map(|rule| format!("If {}", without_control_and_bidi(rule))),
    );
    meta.push(source_label(handler.source).to_owned());
    if handler.timeout != handler.event.default_timeout() {
        meta.push(format!("{}s timeout", handler.timeout.as_secs()));
    }
    let skipped = handler
        .skipped_duplicates
        .iter()
        .map(|source| format!("Also in {}; it runs once.", source_label(*source)));
    let command = std::iter::once(&handler.command)
        .chain(handler.args.iter().flatten())
        .map(|part| without_control_and_bidi(part))
        .collect::<Vec<_>>()
        .join(" ");
    let full = command.clone();
    let mut lines = vec![
        div()
            .id(("hook-command", index))
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_middle()
            .font_family(mono)
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            .child(command)
            .into_any_element(),
    ];
    lines.extend(
        std::iter::once(meta.join(" · "))
            .chain(skipped)
            .map(|line| div().child(line).into_any_element()),
    );
    let warning = disabled_by
        .map(|source| format!("Off: disableAllHooks is set in {}.", source_label(source)))
        .or_else(|| {
            never_runs.map(|rule| format!("Never runs: nothing in Hull matches “{rule}”."))
        });
    lines.extend(warning.map(|warning| {
        div()
            .text_color(cx.hull_theme().status_waiting)
            .child(warning)
            .into_any_element()
    }));
    settings_row(when_text(handler.event), lines, cx)
}

/// Adds an Open button that opens the source file in its default app, without a prompt.
fn with_open(row: gpui::Div, id: String, source: HookSource, path: Option<PathBuf>) -> gpui::Div {
    let Some(path) = path else {
        return row;
    };
    row.child(
        action_button(
            gpui::SharedString::from(id),
            ActionVariant::Default,
            ActionSize::Default,
        )
        .label("Open")
        .flex_shrink_0()
        .accessibility_label(format!("Open {}", source_label(source)))
        .on_click(move |_, window, cx| {
            crate::transcript::links::open_external_file(path.clone(), window, cx);
        }),
    )
}

/// The shared No project state; Open folder runs the same picker as Cmd-O.
fn no_project(cx: &mut Context<SettingsView>) -> gpui::Div {
    empty_state(
        gpui_component::IconName::Folder,
        "No project open",
        "Choose a folder to add a project.",
        cx,
    )
    .child(
        action_button(
            "hooks-open-folder",
            ActionVariant::Primary,
            ActionSize::Default,
        )
        .label("Open folder")
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(crate::shell::OpenFolder), cx);
        }),
    )
}
