//! The Hooks page: the hooks Hull loads for one project, read again each time it shows.

use gpui::{Context, IntoElement as _, ParentElement as _, Styled as _, div, px};
use gpui_component::Disableable as _;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use hull_core::ProjectId;
use hull_runtime::{HookIssue, HookSource, ProjectHooks};
use std::path::PathBuf;

use super::SettingsView;
use super::pages::SettingsPage;
use crate::components::{
    ActionSize, ActionVariant, action_button, loading_status, select_trigger, settings_page,
    settings_row, settings_section,
};
use crate::format::without_control_and_bidi;
use crate::theme::{ActiveHullTheme as _, spacing};

const DEFAULT_TIMEOUT_SECONDS: u64 = 60;
const PROJECT_SELECT_WIDTH: f32 = 220.0;

/// The file's name, whose it is, and the folder it lives in, as Settings names them.
fn source_names(source: HookSource) -> (&'static str, &'static str, &'static str) {
    match source {
        HookSource::UserHooks => ("hooks.json", "user", "Hull data folder"),
        HookSource::UserClaudeSettings => ("~/.claude/settings.json", "user", "Your home folder"),
        HookSource::ProjectHooks => ("hooks.json", "project", "This project’s folder"),
        HookSource::ProjectClaudeSettings => {
            (".claude/settings.json", "project", "This project’s folder")
        }
    }
}

fn source_label(source: HookSource) -> String {
    let (name, scope, _) = source_names(source);
    format!("{name} ({scope})")
}

fn issue_text(issue: HookIssue) -> String {
    match issue {
        HookIssue::InvalidJson => {
            "Isn’t valid JSON, so none of its hooks are loaded. Fix the file before the next run."
                .to_owned()
        }
        HookIssue::Unreadable => "Hull couldn’t read this file.".to_owned(),
        HookIssue::NoHooksObject => "Has no “hooks” section.".to_owned(),
        HookIssue::UnsupportedMatcher => {
            "Has a matcher that nothing in Hull can match, so those hooks never run.".to_owned()
        }
        HookIssue::Entry(message) => {
            let mut chars = message.chars();
            chars.next().map_or_else(String::new, |first| {
                format!("{}{}.", first.to_uppercase(), chars.as_str())
            })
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

    fn render_project_select(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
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
        Some(
            settings_row(
                "Project",
                Some("Project hooks are read from this folder."),
                cx,
            )
            .child(select),
        )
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
        let name = project.map_or("a project", |(_, name)| name.as_str());
        settings_page(
            "Hooks",
            format!(
                "Commands Hull runs around seat activity in {name}. Hull reads these files again before each run."
            ),
            None,
            cx,
        )
        .children(self.render_project_select(cx))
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
        let mut groups = Vec::new();
        if !hooks.diagnostics.is_empty() {
            let rows = hooks
                .diagnostics
                .iter()
                .enumerate()
                .map(|(index, diagnostic)| {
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
                        path_of(diagnostic.source),
                    )
                });
            groups.push(settings_section("Needs attention", None, None, cx).children(rows));
        }
        let mut handlers = hooks.handlers.iter().enumerate().collect::<Vec<_>>();
        handlers.sort_by_key(|(_, handler)| handler.event);
        for chunk in handlers.chunk_by(|(_, left), (_, right)| left.event == right.event) {
            let Some((_, first)) = chunk.first() else {
                continue;
            };
            let rows = chunk.iter().map(|(index, handler)| {
                let matcher = handler.matcher.as_ref().map_or_else(
                    || "No matcher".to_owned(),
                    |matcher| format!("Matcher {}", without_control_and_bidi(matcher)),
                );
                let mut meta = format!("{matcher} · {}", source_label(handler.source));
                let timeout = handler.timeout.as_secs();
                if timeout != DEFAULT_TIMEOUT_SECONDS {
                    meta.push_str(&format!(" · {timeout}s timeout"));
                }
                let skipped = handler
                    .skipped_duplicates
                    .iter()
                    .map(|source| format!("Also in {}; it runs once.", source_label(*source)));
                with_open(
                    settings_row(
                        without_control_and_bidi(&handler.command),
                        std::iter::once(meta)
                            .chain(skipped)
                            .map(|line| div().child(line)),
                        cx,
                    ),
                    format!("hook-{index}"),
                    handler.source,
                    path_of(handler.source),
                )
            });
            groups.push(settings_section(first.event.as_str(), None, None, cx).children(rows));
        }
        if hooks.handlers.is_empty() {
            let project = self
                .hooks_project()
                .map_or("this project", |(_, name)| name.as_str());
            groups.push(
                settings_section("Nothing active", None, None, cx).child(settings_row(
                    format!("No hooks loaded for {project}"),
                    Some(
                        "Add a “hooks” section to any file below and it applies from the next run.",
                    ),
                    cx,
                )),
            );
            let rows = hooks.files.iter().enumerate().map(|(index, file)| {
                let (name, scope, folder) = source_names(file.source);
                let row = settings_row(
                    name,
                    Some(if file.exists {
                        format!("{folder} ({scope})")
                    } else {
                        format!("{folder} ({scope}) · Not found")
                    }),
                    cx,
                );
                if file.exists {
                    with_open(
                        row,
                        format!("hook-file-{index}"),
                        file.source,
                        Some(file.path.clone()),
                    )
                } else {
                    row
                }
            });
            groups.push(settings_section("Where Hull looks", None, None, cx).children(rows));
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

/// Adds a ghost Open button that opens the source file in its default app, without a prompt.
fn with_open(row: gpui::Div, id: String, source: HookSource, path: Option<PathBuf>) -> gpui::Div {
    let Some(path) = path else {
        return row;
    };
    row.child(
        action_button(
            gpui::SharedString::from(id),
            ActionVariant::Default,
            ActionSize::Small,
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
    crate::shell::empty_state("No project open", "Choose a folder to add a project.", cx).child(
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
