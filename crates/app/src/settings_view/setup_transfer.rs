//! Export setup… and Import setup… at the foot of the Settings sidebar, and the Import setup review.

use std::{path::PathBuf, rc::Rc};

use gpui::StatefulInteractiveElement as _;
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, div, px,
};
use gpui_component::{Disableable as _, Icon, v_flex};
use hull_runtime::{
    SetupChange, SetupFolderUse, SetupImportChoices, SetupImportPlan, SetupMcpNeed, SetupSignIn,
    SetupValueKind, auth::AuthProvider,
};

use super::{SettingsEvent, SettingsView, safe_path_text};
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::dialogs::WindowDialogExt as _;
use crate::hull_row::HullRow;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, INLINE_ICON_SIZE, META_SIZE, spacing};
use crate::toast_stack::{Notice, ToastWindowExt as _};

/// The review sheet's width in the approved frame.
const IMPORT_DIALOG_WIDTH: f32 = 560.0;
const IMPORT_DIALOG_MAX_BODY_HEIGHT: f32 = 480.0;
const SETUP_ROW_HEIGHT: f32 = 30.0;

struct SetupToast;

#[cfg(test)]
mod tests;

/// An open Import setup review.
pub(super) struct SetupReview {
    plan: Rc<SetupImportPlan>,
    file_name: String,
    choices: SetupImportChoices,
    applying: bool,
    error: Option<String>,
    dialog: Option<gpui::FocusHandle>,
    scroll: gpui::ScrollHandle,
}

impl SettingsView {
    pub(super) fn render_setup_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.hull_theme();
        let busy = self.setup_task.is_some() || self.runtime_data.is_none();
        let row = |id: &'static str,
                   icon: gpui_kit::assets::IconName,
                   label: &'static str,
                   cx: &mut Context<Self>| {
            let run: fn(&mut Self, &mut gpui::Window, &mut Context<Self>) = if id == "export" {
                Self::export_setup
            } else {
                Self::import_setup
            };
            div()
                .debug_selector(move || format!("settings-setup-{id}"))
                .w_full()
                .px(px(crate::sidebar::SIDEBAR_ROW_INSET))
                .child(
                    HullRow::new(format!("settings-setup-{id}"))
                        .focusable()
                        .items_center()
                        .gap(px(crate::sidebar::SIDEBAR_STATUS_GAP))
                        .h(px(crate::sidebar::SIDEBAR_NAV_ROW_HEIGHT))
                        .px(px(crate::sidebar::SIDEBAR_ROW_PAD_X))
                        .rounded(px(crate::theme::CONTROL_RADIUS))
                        .text_size(px(BODY_SIZE))
                        .text_color(if busy { theme.text_muted } else { theme.text })
                        .accessibility_label(label)
                        .child(
                            Icon::new(icon)
                                .size(px(INLINE_ICON_SIZE))
                                .text_color(theme.text_faint),
                        )
                        .child(label)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if view.setup_task.is_none() {
                                run(view, window, cx);
                            }
                        })),
                )
        };
        v_flex()
            .w_full()
            .gap(px(spacing::XXS))
            .py(px(spacing::SM))
            .child(
                div()
                    .mx(px(crate::sidebar::SIDEBAR_ROW_INSET))
                    .mb(px(spacing::XS))
                    .h(px(1.0))
                    .bg(theme.border),
            )
            .child(row(
                "export",
                gpui_kit::assets::IconName::FileOutput,
                "Export setup…",
                cx,
            ))
            .child(row(
                "import",
                gpui_kit::assets::IconName::FileInput,
                "Import setup…",
                cx,
            ))
            .into_any_element()
    }

    fn export_setup(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let directory = data
            .user_root()
            .or(data.data_dir())
            .map(PathBuf::from)
            .unwrap_or_default();
        let response = cx.prompt_for_new_path(&directory, Some("hull-setup.json"));
        self.setup_task = Some(cx.spawn(async move |this, cx| {
            let destination = match response.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => {
                    drop(this.update(cx, |view, cx| view.finish_setup_task(None, cx)));
                    return;
                }
                Ok(Err(error)) => {
                    let message = format!("Couldn’t open the save panel: {error}");
                    drop(this.update(cx, |view, cx| {
                        view.finish_setup_task(Some(Err(message)), cx)
                    }));
                    return;
                }
                Err(_) => {
                    drop(this.update(cx, |view, cx| view.finish_setup_task(None, cx)));
                    return;
                }
            };
            let name = file_name(&destination);
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.export_setup(destination).await
                })
                .await
                .map(|summary| export_message(&name, &summary))
                .map_err(|error| error.to_string());
            drop(this.update(cx, |view, cx| view.finish_setup_task(Some(result), cx)));
        }));
        cx.notify();
    }

    fn import_setup(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let response = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        self.setup_task = Some(cx.spawn(async move |this, cx| {
            let source = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    let message = format!("Couldn’t open the file panel: {error}");
                    drop(this.update(cx, |view, cx| {
                        view.finish_setup_task(Some(Err(message)), cx)
                    }));
                    return;
                }
                _ => None,
            };
            let Some(source) = source else {
                drop(this.update(cx, |view, cx| view.finish_setup_task(None, cx)));
                return;
            };
            let file_name = file_name(&source);
            let plan = data
                .submit_project_command(move |runtime| async move {
                    runtime.plan_setup_import(source).await
                })
                .await;
            drop(this.update_in(cx, |view, window, cx| match plan {
                Ok(plan) => {
                    view.setup_task = None;
                    view.open_setup_review(plan, file_name, window, cx);
                }
                Err(error) => view.finish_setup_task(Some(Err(error.to_string())), cx),
            }));
        }));
        cx.notify();
    }

    /// Ends an export or a failed import read; `None` means the person cancelled the panel.
    fn finish_setup_task(
        &mut self,
        outcome: Option<Result<String, String>>,
        cx: &mut Context<Self>,
    ) {
        self.setup_task = None;
        if let Some(outcome) = outcome {
            self.show_setup_toast(outcome, cx);
        }
        cx.notify();
    }

    fn show_setup_toast(&self, outcome: Result<String, String>, cx: &mut Context<Self>) {
        let window = self.window_handle;
        cx.defer(move |cx| {
            drop(window.update(cx, |_, window, cx| {
                window.remove_toast::<SetupToast>(cx);
                let notice = match outcome {
                    Ok(message) => Notice::default().message(message),
                    Err(message) => Notice::error()
                        .message(message)
                        .with_dismiss("dismiss-setup-error"),
                };
                window.push_toast(notice.id::<SetupToast>(), cx);
            }));
        });
    }

    fn open_setup_review(
        &mut self,
        plan: SetupImportPlan,
        file_name: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let choices = SetupImportChoices::for_plan(&plan);
        self.setup_review = Some(SetupReview {
            plan: Rc::new(plan),
            file_name,
            choices,
            applying: false,
            error: None,
            dialog: None,
            scroll: gpui::ScrollHandle::new(),
        });
        let weak = cx.weak_entity();
        let owner = window.open_owned_dialog(cx, move |dialog, _, app| {
            let Some(view) = weak.upgrade() else {
                return dialog;
            };
            let Some(review) = view.read(app).setup_review.as_ref() else {
                return dialog;
            };
            let body = review_body(review, &weak, app);
            let footer = review_footer(review, weak.clone(), app);
            let applying = review.applying;
            let closed = weak.clone();
            dialog
                .title("Import setup")
                .gap(px(crate::components::DIALOG_CONTENT_GAP))
                .width(px(IMPORT_DIALOG_WIDTH))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                // Escape is Cancel: it stays shut while importing and clears the review once gone.
                .on_cancel(move |_, _, _| !applying)
                .on_close(move |_, _, app| {
                    drop(closed.update(app, |view, cx| {
                        view.setup_review = None;
                        cx.notify();
                    }));
                })
                .child(body)
                .footer(footer)
        });
        if let Some(review) = self.setup_review.as_mut() {
            review.dialog = Some(owner);
        }
        cx.notify();
    }

    fn close_setup_review(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if let Some(owner) = self
            .setup_review
            .as_ref()
            .and_then(|review| review.dialog.clone())
        {
            let weak = cx.weak_entity();
            window.close_owned_dialog_then(&owner, cx, move |_, cx| {
                drop(weak.update(cx, |view, cx| {
                    view.setup_review = None;
                    cx.notify();
                }));
            });
        }
    }

    fn choose_setup_folder(&mut self, index: usize, cx: &mut Context<Self>) {
        let response = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            drop(this.update(cx, |view, cx| {
                if let (Some(path), Some(review)) = (chosen, view.setup_review.as_mut())
                    && let Some(slot) = review.choices.folders.get_mut(index)
                {
                    *slot = Some(path);
                    cx.notify();
                }
            }));
        })
        .detach();
    }

    fn apply_setup_review(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let (Some(data), Some(review)) = (self.runtime_data.clone(), self.setup_review.as_mut())
        else {
            return;
        };
        if review.applying {
            return;
        }
        review.applying = true;
        review.error = None;
        let plan = SetupImportPlan::clone(&review.plan);
        let choices = review.choices.clone();
        let file_name = review.file_name.clone();
        let window_handle = window.window_handle();
        self.setup_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.apply_setup_import(plan, choices).await
                })
                .await;
            drop(window_handle.update(cx, |_, window, cx| {
                drop(this.update(cx, |view, cx| {
                    view.setup_task = None;
                    match result {
                        Ok(()) => {
                            view.after_setup_import(cx);
                            view.close_setup_review(window, cx);
                            view.show_setup_toast(Ok(format!("Imported {file_name}.")), cx);
                        }
                        Err(error) => {
                            if let Some(review) = view.setup_review.as_mut() {
                                review.applying = false;
                                review.error = Some(error.to_string());
                            }
                        }
                    }
                    cx.notify();
                }));
            }));
        }));
        cx.notify();
    }

    /// Rereads what the import changed: shortcuts, providers, MCP servers, skills and hooks.
    fn after_setup_import(&mut self, cx: &mut Context<Self>) {
        if let Some(keymap) = cx.try_global::<crate::keymap::KeymapState>() {
            let path = keymap.file_path.clone();
            cx.set_global(crate::keymap::KeymapState::load_from_path(path));
            crate::menus::install(cx);
        }
        self.mcp.update(cx, |mcp, cx| mcp.refresh(cx));
        if let Some(skills) = &self.skills {
            skills.update(cx, |skills, cx| skills.refresh(cx));
        }
        self.reload_hooks(cx);
        cx.emit(SettingsEvent::ProviderChanged);
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || safe_path_text(path),
        |name| safe_path_text(name.as_ref()),
    )
}

fn export_message(name: &str, summary: &hull_runtime::SetupExportSummary) -> String {
    let left_out = summary.left_out_hooks.len() + summary.left_out_mcp_servers.len();
    match left_out {
        0 => format!("Exported your setup to {name}."),
        1 => {
            format!("Exported your setup to {name}. Left out 1 command that may hold a credential.")
        }
        count => format!(
            "Exported your setup to {name}. Left out {count} commands that may hold a credential."
        ),
    }
}

/// `a`, `a and b`, `a, b and c`.
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

fn shortcut_label(key: &str) -> String {
    crate::keymap::ACTION_BINDINGS
        .iter()
        .find(|binding| binding.id.key() == key)
        .map_or_else(|| key.to_owned(), |binding| binding.label.to_owned())
}

fn home_relative(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", safe_path_text(rest)),
        None => safe_path_text(path),
    }
}

/// The heading and detail of the Adds or Replaces row.
fn change_summary(plan: &SetupImportPlan, change: SetupChange) -> Option<(String, String)> {
    let mut parts = Vec::new();
    let mut details = Vec::new();
    let default_model = plan
        .providers
        .iter()
        .find(|item| item.name == "Default model" && item.change == change);
    if let Some(default) = default_model {
        parts.push("Default model".to_owned());
        if let Some(model) = &default.detail {
            details.push(format!("Default model becomes {model}."));
        }
    }
    let models: Vec<String> = plan
        .providers
        .iter()
        .filter(|item| item.name != "Default model" && item.change == change)
        .map(|item| item.name.clone())
        .collect();
    if !models.is_empty() {
        parts.push(counted(models.len(), "model", "models"));
        details.push(format!("{}.", join_names(&models)));
    }
    let shortcuts: Vec<String> = plan
        .shortcuts
        .iter()
        .filter(|item| item.change == change)
        .map(|item| shortcut_label(&item.name))
        .collect();
    if !shortcuts.is_empty() {
        parts.push(counted(shortcuts.len(), "shortcut", "shortcuts"));
        details.push(format!("{}.", join_names(&shortcuts)));
    }
    let mut skills: Vec<String> = plan
        .skill_repositories
        .iter()
        .filter(|item| item.change == change)
        .map(|item| format!("github.com/{}", item.name))
        .collect();
    if change == SetupChange::Add {
        skills.extend(
            plan.folders
                .iter()
                .filter(|folder| folder.used_by == SetupFolderUse::SkillSource)
                .map(|folder| safe_path_text(&folder.path)),
        );
    }
    if !skills.is_empty() {
        parts.push(counted(skills.len(), "skill source", "skill sources"));
        details.push(format!("{}.", join_names(&skills)));
    }
    let servers: Vec<String> = plan
        .mcp_servers
        .iter()
        .filter(|server| server.change == change)
        .map(|server| server.name.clone())
        .collect();
    if !servers.is_empty() {
        parts.push(counted(servers.len(), "MCP server", "MCP servers"));
        details.push(format!("{}.", join_names(&servers)));
    }
    let hooks = plan
        .hooks
        .iter()
        .filter(|hook| hook.change == change)
        .count();
    if hooks > 0 {
        parts.push(counted(hooks, "hook", "hooks"));
    }
    (!parts.is_empty()).then(|| (join_names(&parts), details.join(" ")))
}

fn sign_in_name(sign_in: &SetupSignIn) -> String {
    match sign_in {
        SetupSignIn::Account(AuthProvider::OpenAi) => "ChatGPT".to_owned(),
        SetupSignIn::Account(AuthProvider::Anthropic) => "Claude".to_owned(),
        SetupSignIn::ApiKey { provider } => format!("{provider} key"),
        SetupSignIn::ShellVariable { name } => name.clone(),
        SetupSignIn::McpServer(name) => name.clone(),
    }
}

fn need_text(need: &SetupMcpNeed) -> String {
    match need {
        SetupMcpNeed::Value { kind, name } => match kind {
            SetupValueKind::Environment => format!("needs {name}"),
            SetupValueKind::Header => format!("needs the {name} header"),
            SetupValueKind::UrlParameter => format!("needs the {name} URL parameter"),
            SetupValueKind::Argument => format!("needs the value after {name}"),
        },
        SetupMcpNeed::MissingCommand(path) => format!("{} isn’t on this Mac", safe_path_text(path)),
    }
}

fn section_label(text: &'static str, cx: &App) -> AnyElement {
    div()
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().text_muted)
        .child(text)
        .into_any_element()
}

fn summary_row(
    id: impl Into<gpui::ElementId>,
    title: String,
    detail: String,
    trailing: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    use super::tools::{
        settings_row_meta, settings_row_shell, settings_row_stack, settings_row_title,
    };
    settings_row_shell(0., cx)
        .id(id)
        .child(
            settings_row_stack()
                .child(settings_row_title(title, cx))
                .child(settings_row_meta(detail, cx)),
        )
        .children(trailing)
        .into_any_element()
}

fn review_body(
    review: &SetupReview,
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let plan = &review.plan;
    let home = weak
        .upgrade()
        .and_then(|view| view.read(cx).runtime_data.clone())
        .and_then(|data| data.user_root().map(PathBuf::from));
    let exported = plan
        .exported_at()
        .as_utc()
        .to_zoned(jiff::tz::TimeZone::system())
        .strftime("%b %-d")
        .to_string();
    let mut body = v_flex().w_full().gap(px(spacing::XS)).child(
        div()
            .text_size(px(BODY_SIZE))
            .text_color(theme.text_muted)
            .child(format!(
                "{}, exported on {exported}. Credentials, sessions and chat history stay on the other Mac.",
                review.file_name
            )),
    );
    let mut empty = true;
    for (change, label, id) in [
        (SetupChange::Add, "Adds", "setup-adds"),
        (SetupChange::Replace, "Replaces", "setup-replaces"),
    ] {
        if let Some((title, detail)) = change_summary(plan, change) {
            empty = false;
            body = body
                .child(section_label(label, cx))
                .child(summary_row(id, title, detail, None, cx));
        }
    }
    let missing: Vec<_> = plan
        .folders
        .iter()
        .enumerate()
        .filter(|(_, folder)| !folder.exists)
        .collect();
    if !missing.is_empty() {
        body = body.child(section_label("Choose a folder on this Mac", cx));
        for (index, folder) in missing {
            let chosen = review.choices.folders.get(index).cloned().flatten();
            let detail = match (&chosen, &folder.used_by) {
                (Some(path), _) => format!("Uses {}.", home_relative(path, home.as_deref())),
                (None, SetupFolderUse::SkillSource) => {
                    "This skill source folder isn’t on this Mac.".to_owned()
                }
                (None, SetupFolderUse::McpServer(name)) => {
                    format!("{name} runs in this folder, which isn’t on this Mac.")
                }
            };
            let weak = weak.clone();
            let path = home_relative(&folder.path, home.as_deref());
            let choose = action_button(
                format!("setup-choose-folder-{index}"),
                ActionVariant::Default,
                ActionSize::Small,
            )
            .label(if chosen.is_some() {
                "Change…"
            } else {
                "Choose…"
            })
            .accessibility_label(format!("Choose a folder for {path}"))
            .disabled(review.applying)
            .on_click(move |_, _, app| {
                drop(weak.update(app, |view, cx| view.choose_setup_folder(index, cx)));
            });
            body = body.child(summary_row(
                format!("setup-folder-{index}"),
                path,
                detail,
                Some(choose.into_any_element()),
                cx,
            ));
        }
    }
    if !plan.sign_ins.is_empty() {
        empty = false;
        let names: Vec<String> = plan.sign_ins.iter().map(sign_in_name).collect();
        body = body
            .child(section_label("Sign in again after import", cx))
            .child(summary_row(
                "setup-sign-ins",
                join_names(&names),
                "Sign in from Settings after importing.".to_owned(),
                None,
                cx,
            ));
    }
    let hooks = plan
        .hooks
        .iter()
        .enumerate()
        .filter(|(_, preview)| preview.change != SetupChange::Same);
    let servers = plan
        .mcp_servers
        .iter()
        .enumerate()
        .filter(|(_, preview)| preview.change != SetupChange::Same);
    let mut commands = Vec::new();
    for (index, preview) in hooks {
        let mut detail = format!("Hook · {}", preview.hook.event);
        if let Some(matcher) = &preview.hook.matcher {
            detail.push_str(&format!(" · matcher {matcher}"));
        }
        let enabled = review
            .choices
            .enabled_hooks
            .get(index)
            .copied()
            .unwrap_or(false);
        commands.push(command_row(
            format!("setup-hook-{index}"),
            &preview.hook.command,
            detail,
            enabled,
            review.applying,
            weak.clone(),
            move |choices| choices.enabled_hooks.get_mut(index),
            cx,
        ));
    }
    for (index, preview) in servers {
        let mut detail = format!("MCP server · {}", preview.name);
        for need in &preview.needs {
            detail.push_str(" · ");
            detail.push_str(&need_text(need));
        }
        let enabled = review
            .choices
            .enabled_mcp_servers
            .get(index)
            .copied()
            .unwrap_or(false);
        commands.push(command_row(
            format!("setup-mcp-{index}"),
            &preview.command,
            detail,
            enabled,
            review.applying,
            weak.clone(),
            move |choices| choices.enabled_mcp_servers.get_mut(index),
            cx,
        ));
    }
    if !commands.is_empty() {
        empty = false;
        body = body
            .child(section_label(
                "Commands stay off until you turn them on",
                cx,
            ))
            .children(commands);
    }
    if empty {
        body = body.child(
            div()
                .text_size(px(BODY_SIZE))
                .child("Everything in this file is already on this Mac."),
        );
    }
    if let Some(error) = &review.error {
        body = body.child(
            div()
                .id("setup-import-error")
                .role(gpui::Role::Status)
                .aria_label(error.clone())
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(error.clone()),
        );
    }
    div()
        .w_full()
        .max_h(px(IMPORT_DIALOG_MAX_BODY_HEIGHT))
        .child(crate::components::scroll_region_y(
            "setup-import-scroll",
            &review.scroll,
            div().w_full().child(body),
        ))
        .into_any_element()
}

#[expect(
    clippy::too_many_arguments,
    reason = "One row per command; the slot picks the hook or server switch it changes."
)]
fn command_row(
    id: String,
    command: &str,
    detail: String,
    enabled: bool,
    applying: bool,
    weak: gpui::WeakEntity<SettingsView>,
    slot: impl Fn(&mut SetupImportChoices) -> Option<&mut bool> + 'static,
    cx: &App,
) -> AnyElement {
    let command = crate::transcript::without_control_and_bidi(command);
    let toggle = crate::components::toggle(format!("{id}-switch"), enabled, applying, cx)
        .accessibility_label(format!("Turn on {command}"))
        .on_change(move |checked, _, _, app| {
            drop(weak.update(app, |view, cx| {
                if let Some(review) = view.setup_review.as_mut()
                    && let Some(value) = slot(&mut review.choices)
                {
                    *value = checked;
                    cx.notify();
                }
            }));
        });
    div()
        .min_h(px(SETUP_ROW_HEIGHT))
        .child(summary_row(
            id,
            command,
            detail,
            Some(toggle.into_any_element()),
            cx,
        ))
        .into_any_element()
}

fn review_footer(
    review: &SetupReview,
    weak: gpui::WeakEntity<SettingsView>,
    cx: &App,
) -> gpui_component::dialog::DialogFooter {
    let cancel = weak.clone();
    crate::components::dialog_footer(cx)
        .child(
            action_button(
                "setup-import-cancel",
                ActionVariant::Default,
                ActionSize::Default,
            )
            .label("Cancel")
            .w(px(crate::components::DIALOG_SECONDARY_ACTION_WIDTH))
            .disabled(review.applying)
            .on_click(move |_, window, app| {
                drop(cancel.update(app, |view, cx| view.close_setup_review(window, cx)));
            }),
        )
        .child(
            action_button(
                "setup-import-apply",
                ActionVariant::Primary,
                ActionSize::Default,
            )
            .label(if review.applying {
                "Importing…"
            } else {
                "Import"
            })
            .disabled(review.applying)
            .on_click(move |_, window, app| {
                drop(weak.update(app, |view, cx| view.apply_setup_review(window, cx)));
            }),
        )
}
