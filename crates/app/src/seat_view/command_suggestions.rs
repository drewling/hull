use gpui::{
    Context, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use hull_runtime::commands::{CommandKind, CommandScope};

use crate::theme::{
    ActiveHullTheme as _, CHAT_COLUMN_MAX_WIDTH, LIST_ROW_HEIGHT, META_SIZE, spacing,
};

use super::SeatView;

impl SeatView {
    pub(super) fn update_command_suggestions(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        if !text.starts_with('/') || self.command_registry.is_some() || self.command_task.is_some()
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
                view.command_registry = Some(result);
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
        let query = text
            .strip_prefix('/')?
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_lowercase();
        if self.command_dismissed.as_deref() == Some(text.as_str()) {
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
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().status_error)
                        .child(error.clone()),
                )
            }
            Ok(registry) => {
                let mut found = false;
                for (index, entry) in registry
                    .entries()
                    .iter()
                    .filter(|entry| entry.name.to_lowercase().starts_with(&query))
                    .enumerate()
                {
                    found = true;
                    let source = match (entry.kind, entry.scope) {
                        (CommandKind::BuiltIn, _) => "Hull",
                        (CommandKind::Custom, Some(CommandScope::Project)) => "Project command",
                        (CommandKind::Custom, Some(CommandScope::User)) => "User command",
                        (CommandKind::Skill, Some(CommandScope::Project)) => "Project skill",
                        (CommandKind::Skill, Some(CommandScope::User)) => "User skill",
                        _ => "Command",
                    };
                    let value = format!("/{} ", entry.name);
                    let label = format!("/{} · {} · {}", entry.name, source, entry.description);
                    let source_path = entry.source.as_ref().map_or_else(
                        || "Hull built-in".to_owned(),
                        |path| path.display().to_string(),
                    );
                    panel = panel.child(
                        Button::new(("seat-command-suggestion", index))
                            .ghost()
                            .label(label)
                            .tooltip(source_path)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.select_command_suggestion(&value, window, cx)
                            })),
                    );
                }
                if !found {
                    panel = panel.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .child("No commands or skills match."),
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
