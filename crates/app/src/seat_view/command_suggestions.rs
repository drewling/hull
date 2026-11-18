use gpui::{
    Context, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_kit::TestSupportExt;
use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::theme::{ActiveHullTheme as _, LIST_ROW_HEIGHT, META_SIZE, spacing};

use super::SeatView;

pub(super) struct CommandDiscoveryError {
    message: String,
    query: String,
}

fn command_query(text: &str) -> Option<String> {
    Some(
        text.strip_prefix('/')?
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_lowercase(),
    )
}

impl SeatView {
    pub(super) fn update_command_suggestions(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        let Some(query) = command_query(&text) else {
            if self.command_registry.as_ref().is_some_and(Result::is_err) {
                self.command_registry = None;
            }
            return;
        };
        if self.command_task.is_some()
            || self
                .command_registry
                .as_ref()
                .is_some_and(|result| match result {
                    Ok(_) => true,
                    Err(error) => error.query == query,
                })
        {
            return;
        }
        let project = self.project_seat.as_ref().map(|(data, _)| data.clone());
        let host = self.data.clone();
        self.command_task = Some(cx.spawn(async move |this, cx| {
            let result = match project {
                Some(project) => project.discover_commands().await,
                None => host.discover_host_commands().await,
            };
            // A released seat view no longer needs the discovery result.
            this.update(cx, |view, cx| {
                view.command_task = None;
                let failed = result.is_err();
                view.command_registry =
                    Some(result.map_err(|message| CommandDiscoveryError { message, query }));
                if failed {
                    // An edit made while discovery was in flight still deserves one attempt.
                    view.update_command_suggestions(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn render_command_suggestions(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let text = self.editor.read(cx).value();
        let query = command_query(&text)?;
        if self.command_dismissed.as_deref() == Some(text.as_str()) {
            return None;
        }
        if self.command_task.is_some() {
            return None;
        }
        let registry = self.command_registry.as_ref()?;
        let mut panel = div()
            .id("seat-command-suggestions")
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .max_h(px(LIST_ROW_HEIGHT * 8.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(spacing::XS));
        match registry {
            Err(error) => {
                panel = panel.child(
                    div()
                        .id("command-discovery-error")
                        .role(gpui::Role::Status)
                        .aria_label(error.message.clone())
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().status_error)
                        .child(error.message.clone())
                        .test_support(),
                )
            }
            Ok(registry) => {
                let mut found = false;
                for source in [
                    "Hull",
                    "Project command",
                    "User command",
                    "Project skill",
                    "User skill",
                    "Command",
                ] {
                    let mut heading = false;
                    for (index, entry) in
                        registry.entries().iter().enumerate().filter(|(_, entry)| {
                            command_source(entry) == source
                                && entry.name.to_lowercase().starts_with(&query)
                        })
                    {
                        if !heading {
                            panel = panel.child(
                                div()
                                    .id(format!("command-heading-{source}"))
                                    .role(gpui::Role::Heading)
                                    .aria_label(source)
                                    .text_size(px(META_SIZE))
                                    .text_color(cx.hull_theme().text_muted)
                                    .child(source)
                                    .test_support(),
                            );
                            heading = true;
                        }
                        found = true;
                        panel = panel.child(Self::render_command_entry(index, entry, cx));
                    }
                }
                if !found {
                    panel = panel.child(
                        div()
                            .id("command-no-matches")
                            .role(gpui::Role::Status)
                            .aria_label("No commands or skills match.")
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .child("No commands or skills match.")
                            .test_support(),
                    );
                }
                for diagnostic in registry.diagnostics() {
                    panel = panel.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .child(format!(
                                "{}: {}",
                                diagnostic.source.display(),
                                diagnostic.message
                            )),
                    );
                }
            }
        }
        Some(panel)
    }

    fn render_command_entry(index: usize, entry: &CommandEntry, cx: &mut Context<Self>) -> Button {
        let source = command_source(entry);
        let value = format!("/{} ", entry.name);
        let label = format!("/{} · {} · {}", entry.name, source, entry.description);
        let source_path = entry.source.as_ref().map_or_else(
            || "Hull built-in".to_owned(),
            |path| path.display().to_string(),
        );
        Button::new(("seat-command-suggestion", index))
            .w_full()
            .justify_start()
            .ghost()
            .label(label)
            .tooltip(source_path)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.select_command_suggestion(&value, window, cx)
            }))
    }

    fn select_command_suggestion(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_dismissed = Some(value.to_owned());
        self.editor.update(cx, |editor, cx| {
            editor.replace_all(value, window, cx);
            editor.set_selected_range(value.len()..value.len(), cx);
        });
        self.focus_composer(window, cx);
        cx.notify();
    }
}

fn command_source(entry: &CommandEntry) -> &'static str {
    match (entry.kind, entry.scope) {
        (CommandKind::BuiltIn, _) => "Hull",
        (CommandKind::Custom, Some(CommandScope::Project)) => "Project command",
        (CommandKind::Custom, Some(CommandScope::User)) => "User command",
        (CommandKind::Skill, Some(CommandScope::Project)) => "Project skill",
        (CommandKind::Skill, Some(CommandScope::User)) => "User skill",
        (CommandKind::Skill, None) => "Hull skill",
        _ => "Command",
    }
}

#[cfg(test)]
mod tests;
