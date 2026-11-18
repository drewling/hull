use gpui::prelude::FluentBuilder;
use gpui::{
    Context, Focusable, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use gpui_component::Selectable;
use gpui_component::button::{Button, ButtonVariants};
use gpui_kit::TestSupportExt;
use hull_runtime::commands::{CommandEntry, CommandKind, CommandRegistry, CommandScope};

use crate::theme::{ActiveHullTheme as _, META_SIZE, SURFACE_RADIUS, spacing};

const SUGGESTION_MENU_WIDTH: f32 = 360.0;
const SUGGESTION_ROW_HEIGHT: f32 = 28.0;
const SUGGESTION_NAME_WIDTH: f32 = 96.0;
const COMMAND_SOURCES: [&str; 7] = [
    "Project skill",
    "User skill",
    "Hull skill",
    "Project command",
    "User command",
    "Hull",
    "Command",
];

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

fn matching_commands<'a>(
    registry: &'a CommandRegistry,
    query: &str,
) -> Vec<(usize, &'a CommandEntry)> {
    COMMAND_SOURCES
        .iter()
        .flat_map(|source| {
            registry
                .entries()
                .iter()
                .enumerate()
                .filter(move |(_, entry)| {
                    command_source(entry) == *source && entry.name.to_lowercase().starts_with(query)
                })
        })
        .collect()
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
            .debug_selector(|| "seat-command-suggestions".to_owned())
            .w(px(SUGGESTION_MENU_WIDTH))
            .max_w_full()
            .max_h(px(SUGGESTION_ROW_HEIGHT * 8.0))
            .overflow_y_scroll()
            .track_scroll(&self.command_scroll)
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .p(px(spacing::XXS))
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(cx.hull_theme().border)
            .bg(cx.hull_theme().raised)
            .shadow_md();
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
                let matches = matching_commands(registry, &query);
                let mut heading = None;
                for (index, entry) in &matches {
                    let source = command_source(entry);
                    if heading != Some(source) {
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
                        heading = Some(source);
                    }
                    panel = panel.child(Self::render_command_entry(
                        *index,
                        entry,
                        self.command_selected == Some(*index),
                        cx,
                    ));
                }
                if matches.is_empty() {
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

    fn render_command_entry(
        index: usize,
        entry: &CommandEntry,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let source = command_source(entry);
        let value = format!("/{} ", entry.name);
        let label = format!("/{} · {} · {}", entry.name, source, entry.description);
        let label = if selected {
            format!("Selected: {label}")
        } else {
            label
        };
        let source_path = entry.source.as_ref().map_or_else(
            || "Hull built-in".to_owned(),
            |path| path.display().to_string(),
        );
        Button::new(("seat-command-suggestion", index))
            .w_full()
            .h(px(SUGGESTION_ROW_HEIGHT))
            .justify_start()
            .ghost()
            .selected(selected)
            .accessibility_label(label)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .child(
                        div()
                            .w(px(SUGGESTION_NAME_WIDTH))
                            .flex_shrink_0()
                            .truncate()
                            .child(format!("/{}", entry.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.hull_theme().text_muted)
                            .child(entry.description.clone()),
                    )
                    .when(selected, |row| {
                        row.child(div().text_color(cx.hull_theme().text_muted).child("Return"))
                    }),
            )
            .tooltip(source_path)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.select_command_suggestion(&value, window, cx)
            }))
    }

    pub(super) fn handle_command_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.editor.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        let text = self.editor.read(cx).value().to_string();
        let Some(query) = command_query(&text) else {
            return false;
        };
        if self.command_dismissed.as_deref() == Some(text.as_str())
            || self.command_task.is_some()
            || self.command_registry.is_none()
        {
            return false;
        }
        if key == "escape" {
            self.command_dismissed = Some(text);
            self.command_selected = None;
            cx.notify();
            return true;
        }
        if text.chars().any(char::is_whitespace) {
            return false;
        }
        let Some(Ok(registry)) = &self.command_registry else {
            return false;
        };
        let matches: Vec<_> = matching_commands(registry, &query)
            .into_iter()
            .map(|(index, entry)| (index, command_source(entry)))
            .collect();
        if matches.is_empty() {
            return false;
        }
        let current = self.command_selected.and_then(|index| {
            matches
                .iter()
                .position(|(candidate, _)| *candidate == index)
        });
        match key {
            "up" => self.move_command_selection(true, current, &matches, cx),
            "down" => self.move_command_selection(false, current, &matches, cx),
            "enter" => {
                let Some(position) = current else {
                    return false;
                };
                let Some(entry) = matches
                    .get(position)
                    .and_then(|(index, _)| registry.entries().get(*index))
                else {
                    return false;
                };
                let value = format!("/{} ", entry.name);
                self.command_selected = None;
                self.command_enter_pending = true;
                self.select_command_suggestion(&value, window, cx);
                true
            }
            _ => false,
        }
    }

    fn move_command_selection(
        &mut self,
        backwards: bool,
        current: Option<usize>,
        matches: &[(usize, &str)],
        cx: &mut Context<Self>,
    ) -> bool {
        let position = match (backwards, current) {
            (true, Some(position)) => position.saturating_sub(1),
            (true, None) => matches.len().saturating_sub(1),
            (_, Some(position)) => (position + 1).min(matches.len().saturating_sub(1)),
            _ => 0,
        };
        let Some((index, _)) = matches.get(position) else {
            return false;
        };
        self.command_selected = Some(*index);
        let (headings, _) =
            matches
                .iter()
                .take(position + 1)
                .fold((0, None), |(count, last), (_, source)| {
                    (count + usize::from(last != Some(*source)), Some(*source))
                });
        self.command_scroll.scroll_to_item(position + headings);
        cx.notify();
        true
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
