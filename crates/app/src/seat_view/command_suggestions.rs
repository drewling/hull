use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Focusable, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px, svg,
};
use gpui_component::{ElementExt as _, FocusableExt as _, Icon, ThemeStyled as _, button::Button};
use gpui_kit::TestSupportExt;
use hull_runtime::commands::{CommandEntry, CommandKind, CommandRegistry, CommandScope};

use crate::components::{ActionVariant, apply_action_variant};
use crate::theme::{ActiveHullTheme as _, INLINE_ICON_SIZE, META_SIZE, spacing};

use super::SeatView;

pub(super) type CommandRowFocus = (gpui::FocusHandle, std::rc::Rc<std::cell::Cell<bool>>);

const COMMAND_MENU_WIDTH: f32 = 360.0;
const COMMAND_MENU_MAX_HEIGHT: f32 = 398.0;
const COMMAND_MENU_NAME_WIDTH: f32 = 96.0;

pub(crate) fn command_footer_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new(
            "escape",
            gpui_component::input::Escape,
            Some("CommandSuggestionFooter"),
        ),
        gpui::KeyBinding::new(
            "enter",
            super::OpenSkillsSettings,
            Some("CommandSuggestionFooter"),
        ),
    ]
}

pub(super) struct CommandDiscoveryError {
    query: String,
    identity: std::rc::Rc<()>,
}

#[derive(Clone, Copy)]
pub(super) enum CommandSuggestionKeyAction {
    MoveUp,
    MoveDown,
    Escape,
    Enter { secondary: bool, shift: bool },
}

fn command_query(text: &str) -> Option<String> {
    let name = text.strip_prefix('/')?;
    (!name.contains(char::is_whitespace)).then(|| name.to_lowercase())
}

const COMMAND_SOURCES: [&str; 6] = [
    "Project commands",
    "User commands",
    "Project skills",
    "User skills",
    "Hull skills",
    "Built in",
];

impl SeatView {
    pub(super) fn sync_command_error_toast(&self, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let window = self.window_handle;
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, cx| view.show_command_error_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_command_error_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("command-discovery", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let Some(Err(error)) = &self.command_registry else {
            return;
        };
        let text = self.editor.read(cx).value();
        if !self.active
            || self.command_task.is_some()
            || self.command_dismissed.as_deref() == Some(text.as_str())
            || command_query(&text).as_ref() != Some(&error.query)
            || self
                .command_error_dismissed
                .as_ref()
                .is_some_and(|id| std::rc::Rc::ptr_eq(id, &error.identity))
        {
            return;
        }
        let target = self.target;
        let query = error.query.clone();
        let identity = error.identity.clone();
        let dismissed = identity.clone();
        let dismiss = cx.weak_entity();
        let retry = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t load commands.")
                .persistent()
                .with_dismiss("command-discovery-dismiss")
                .on_dismiss(move |_, cx| {
                    dismiss
                        .update(cx, |view, cx| {
                            if view
                                .command_registry
                                .as_ref()
                                .and_then(|result| result.as_ref().err())
                                .is_some_and(|error| {
                                    std::rc::Rc::ptr_eq(&error.identity, &dismissed)
                                })
                            {
                                view.command_error_dismissed = Some(dismissed.clone());
                                cx.notify();
                            }
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let weak = retry.clone();
                    let query = query.clone();
                    let identity = identity.clone();
                    crate::theme::toast_retry("command-discovery-retry").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                let text = view.editor.read(cx).value();
                                if view.active
                                    && view.target == target
                                    && view.command_task.is_none()
                                    && view.command_dismissed.as_deref() != Some(text.as_str())
                                    && !view.transcript.read(cx).is_initial_hull_history_pending()
                                    && command_query(&text).as_ref() == Some(&query)
                                    && view
                                        .command_registry
                                        .as_ref()
                                        .and_then(|result| result.as_ref().err())
                                        .is_some_and(|error| {
                                            std::rc::Rc::ptr_eq(&error.identity, &identity)
                                        })
                                    && !view
                                        .command_error_dismissed
                                        .as_ref()
                                        .is_some_and(|id| std::rc::Rc::ptr_eq(id, &identity))
                                {
                                    view.command_registry = None;
                                    view.focus_composer(window, cx);
                                    view.update_command_suggestions(cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    pub(super) fn update_command_suggestions(&mut self, cx: &mut Context<Self>) {
        self.sync_command_error_toast(cx);
        let text = self.editor.read(cx).value();
        let Some(query) = command_query(&text) else {
            self.command_task = None;
            self.command_registry = None;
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
                view.command_registry = Some(result.map_err(|_| CommandDiscoveryError {
                    query,
                    identity: std::rc::Rc::new(()),
                }));
                view.sync_command_error_toast(cx);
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
        window: &Window,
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
        let fallback = self.command_fallback.1.get();
        let was_fallback = self.command_fallback_was_active.replace(fallback);
        if fallback != was_fallback {
            for (_, was_focused) in self.command_row_focus.borrow().values() {
                was_focused.set(false);
            }
            if fallback {
                self.command_reveal_pending.set(true);
                self.command_footer_was_focused.set(false);
            }
        }
        let height_limit = px(COMMAND_MENU_MAX_HEIGHT);
        let mut panel = div()
            .id("seat-command-list")
            .w_full()
            .min_h_0()
            .when(!fallback, |list| {
                list.max_h(
                    (height_limit - px(crate::theme::CONTROL_HEIGHT + spacing::XS)).max(px(0.)),
                )
                .overflow_y_scroll()
                .track_scroll(&self.command_scroll)
            })
            .when(fallback, |list| list.flex_none())
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS));
        match registry {
            Err(_) => return None,
            Ok(registry) => {
                let indices = command_suggestion_indices(registry, &query);
                let selected = self
                    .command_selected_index
                    .filter(|index| indices.contains(index))
                    .or_else(|| indices.first().copied());
                let mut found = false;
                for source in COMMAND_SOURCES {
                    let mut heading = false;
                    for (index, entry) in matching_commands(registry, &query, source) {
                        if !heading {
                            panel = panel.child(
                                div()
                                    .id(format!("command-heading-{source}"))
                                    .role(gpui::Role::Heading)
                                    .aria_label(source)
                                    .pl(px(spacing::COMPACT))
                                    .text_size(px(crate::theme::LABEL_SIZE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(cx.hull_theme().text_faint)
                                    .child(source)
                                    .test_support(),
                            );
                            heading = true;
                        }
                        found = true;
                        let highlighted = selected == Some(index)
                            && self.editor.read(cx).focus_handle(cx).is_focused(window);
                        let (scroll, active) = self.command_fallback.clone();
                        let pending = self.command_reveal_pending.clone();
                        let (focus, was_focused) = self
                            .command_row_focus
                            .borrow_mut()
                            .entry(index)
                            .or_insert_with(|| (cx.focus_handle(), Default::default()))
                            .clone();
                        let focus_scroll = if fallback {
                            scroll.clone()
                        } else {
                            self.command_scroll.clone()
                        };
                        panel = panel.child(
                            div()
                                .id(("command-reveal", index))
                                .track_focus(&focus)
                                .tab_stop(false)
                                .on_prepaint(crate::components::reveal_focused(
                                    focus_scroll,
                                    focus,
                                    was_focused,
                                ))
                                .on_prepaint(crate::components::reveal_keyboard_highlight(
                                    scroll,
                                    active,
                                    highlighted,
                                    pending,
                                ))
                                .child(Self::render_command_entry(
                                    index,
                                    entry,
                                    highlighted,
                                    (&text, self.target),
                                    cx,
                                )),
                        );
                    }
                }
                if !found {
                    let message = format!("No commands or skills match “{query}”");
                    panel = panel.child(
                        crate::components::composer_menu_row(false, cx)
                            .id("command-no-matches")
                            .role(gpui::Role::Status)
                            .aria_label(message.clone())
                            .h_auto()
                            .min_h(px(crate::theme::CONTROL_HEIGHT))
                            .px(px(spacing::COMPACT))
                            .child(message)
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
        let manage_skills =
            apply_action_variant(Button::new("manage-skills"), ActionVariant::Ghost);
        let target = self.target;
        let rendered_draft = text.to_string();
        Some(
            crate::components::composer_menu_shell("seat-command-suggestions", cx)
                .max_h(height_limit)
                .map(|shell| {
                    crate::components::popup_fallback_scroll(shell, &self.command_fallback)
                })
                .w(px(COMMAND_MENU_WIDTH))
                .max_w_full()
                .min_h_0()
                .child(panel)
                .child(
                    div()
                        .id("command-footer-reveal")
                        .track_focus(&self.command_footer_focus)
                        .tab_stop(false)
                        .when(fallback, |footer| {
                            footer.on_prepaint(crate::components::reveal_focused(
                                self.command_fallback.0.clone(),
                                self.command_footer_focus.clone(),
                                self.command_footer_was_focused.clone(),
                            ))
                        })
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(cx.hull_theme().border)
                        .child(
                            manage_skills
                                .key_context("CommandSuggestionFooter")
                                .on_action(cx.listener(
                                    |this, _: &gpui_component::input::Escape, window, cx| {
                                        if this.handle_command_suggestion_action(
                                            CommandSuggestionKeyAction::Escape,
                                            window,
                                            cx,
                                        ) {
                                            this.focus_composer(window, cx);
                                            window.prevent_default();
                                            cx.stop_propagation();
                                        }
                                    },
                                ))
                                .accessibility_label("Manage skills")
                                .menu_row_style(cx)
                                .focus_ring(false)
                                .focus(|style| {
                                    crate::components::composer_menu_row_focus(style, cx)
                                })
                                .w_full()
                                .h(px(crate::theme::CONTROL_HEIGHT))
                                .pl(px(spacing::COMPACT))
                                .justify_start()
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(spacing::ICON_GAP))
                                        .child(
                                            Icon::new(gpui_kit::assets::IconName::Settings2)
                                                .size(px(crate::theme::ICON_SIZE))
                                                .text_color(cx.hull_theme().text_muted),
                                        )
                                        .child("Manage skills…"),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let current = this.editor.read(cx).value();
                                    if this.active
                                        && this.target == target
                                        && current.as_str() == rendered_draft.as_str()
                                        && this.command_dismissed.as_deref()
                                            != Some(current.as_str())
                                        && this.command_task.is_none()
                                        && this.command_registry.is_some()
                                        && !this
                                            .transcript
                                            .read(cx)
                                            .is_initial_hull_history_pending()
                                    {
                                        window.dispatch_action(
                                            Box::new(super::OpenSkillsSettings),
                                            cx,
                                        );
                                    }
                                })),
                        ),
                ),
        )
    }

    fn render_command_entry(
        index: usize,
        entry: &CommandEntry,
        selected: bool,
        rendered: (&str, super::SeatViewTarget),
        cx: &mut Context<Self>,
    ) -> Button {
        let (rendered_draft, target) = rendered;
        let rendered_draft = rendered_draft.to_owned();
        let rendered_entry = entry.clone();
        let source = command_source(entry);
        let value = format!("/{} ", entry.name);
        let label = format!("/{} · {} · {}", entry.name, source, entry.description);
        let accessibility_label = if selected {
            format!("{label}, selected")
        } else {
            label.clone()
        };
        let source_path = entry.source.as_ref().map_or_else(
            || "Hull built-in".to_owned(),
            |path| path.display().to_string(),
        );
        let button = Button::new(format!("seat-command-suggestion-{target:?}-{index}"));
        apply_action_variant(button, ActionVariant::Ghost)
            .w_full()
            .h(px(crate::theme::CONTROL_HEIGHT))
            .menu_row_style(cx)
            .focus_ring(false)
            .focus(|style| crate::components::composer_menu_row_focus(style, cx))
            .px_0()
            .justify_start()
            .child(
                crate::components::composer_menu_row(false, cx)
                    .when(selected, |row| row.bg(cx.hull_theme().selected))
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .w(px(COMMAND_MENU_NAME_WIDTH))
                            .flex_shrink_0()
                            .text_size(px(crate::theme::BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(cx.hull_theme().text)
                            .truncate()
                            .child(format!("/{}", entry.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .truncate()
                            .child(entry.description.clone()),
                    )
                    .when(selected, |row| {
                        row.child(
                            svg()
                                .path("icons/corner-down-left.svg")
                                .size(px(INLINE_ICON_SIZE))
                                .flex_shrink_0()
                                .text_color(cx.hull_theme().text_faint),
                        )
                    }),
            )
            .accessibility_label(accessibility_label)
            .tooltip(format!("/{} · {source_path}", entry.name))
            .on_click(cx.listener(move |view, _, window, cx| {
                let current = view.editor.read(cx).value();
                let eligible = view.active
                    && view.target == target
                    && current.as_str() == rendered_draft
                    && !view.transcript.read(cx).is_initial_hull_history_pending()
                    && view.command_task.is_none()
                    && view.command_dismissed.as_deref() != Some(current.as_str())
                    && command_query(&current).is_some_and(|query| {
                        view.command_registry
                            .as_ref()
                            .and_then(|result| result.as_ref().ok())
                            .is_some_and(|registry| {
                                command_suggestion_indices(registry, &query)
                                    .into_iter()
                                    .any(|index| {
                                        registry.entries().get(index) == Some(&rendered_entry)
                                    })
                            })
                    });
                if eligible {
                    view.select_command_suggestion(&value, window, cx);
                }
            }))
    }

    pub(super) fn handle_command_suggestion_action(
        &mut self,
        action: CommandSuggestionKeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let text = self.editor.read(cx).value().to_string();
        let Some(query) = command_query(&text) else {
            return false;
        };
        if self.transcript.read(cx).is_initial_hull_history_pending()
            || self.command_task.is_some()
            || self.command_dismissed.as_deref() == Some(text.as_str())
        {
            return false;
        }
        let indices = self
            .command_registry
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map_or_else(Vec::new, |registry| {
                command_suggestion_indices(registry, &query)
            });
        match action {
            CommandSuggestionKeyAction::Escape => {
                self.command_dismissed = Some(text);
                self.command_selected_index = None;
                cx.notify();
                true
            }
            CommandSuggestionKeyAction::MoveUp | CommandSuggestionKeyAction::MoveDown
                if !indices.is_empty() =>
            {
                self.step_command_selection(
                    matches!(action, CommandSuggestionKeyAction::MoveDown),
                    &query,
                    &indices,
                    cx,
                );
                true
            }
            CommandSuggestionKeyAction::Enter {
                secondary: false,
                shift: false,
            } if self.command_registry.is_some() => {
                if indices.is_empty() {
                    // Enter belongs to the visible menu, even when it has no choice to insert.
                    return true;
                }
                let Some(selected) = self
                    .command_selected_index
                    .filter(|selected| indices.contains(selected))
                    .or_else(|| indices.first().copied())
                else {
                    return false;
                };
                let Some(name) = self
                    .command_registry
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .and_then(|registry| registry.entries().get(selected))
                    .map(|entry| entry.name.clone())
                else {
                    return false;
                };
                self.select_command_suggestion(&format!("/{name} "), window, cx);
                true
            }
            _ => false,
        }
    }

    fn step_command_selection(
        &mut self,
        forward: bool,
        query: &str,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) {
        let Some(Ok(registry)) = self.command_registry.as_ref() else {
            return;
        };
        let current = self
            .command_selected_index
            .and_then(|selected| indices.iter().position(|index| *index == selected))
            .or_else(|| (!indices.is_empty()).then_some(0));
        let Some(position) = crate::list_nav::step_wrapping(current, indices.len(), forward) else {
            return;
        };
        self.command_selected_index = indices.get(position).copied();
        if self.command_fallback.1.get() {
            self.command_reveal_pending.set(true);
        }
        if let Some(selected) = self.command_selected_index
            && let Some(scroll_index) = command_suggestion_scroll_index(registry, query, selected)
        {
            self.command_scroll.scroll_to_item(scroll_index);
        }
        cx.notify();
    }

    fn select_command_suggestion(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.editor.update(cx, |editor, cx| {
            let end = editor.value().len();
            let label = value.trim_end();
            let token = gpui_component::input::InlineToken::new(label.to_owned(), value.to_owned())
                .with_label(label.to_owned());
            editor
                .replace_range_with_token(0..end, token, window, cx)
                .is_ok()
        });
        if !inserted {
            return;
        }
        self.command_dismissed = Some(value.to_owned());
        self.command_selected_index = None;
        self.command_scroll.scroll_to_item(0);
        self.focus_composer(window, cx);
        cx.notify();
    }
}

fn matching_commands<'a>(
    registry: &'a CommandRegistry,
    query: &'a str,
    source: &'static str,
) -> impl Iterator<Item = (usize, &'a CommandEntry)> + 'a {
    registry
        .entries()
        .iter()
        .enumerate()
        .filter(move |(_, entry)| {
            command_source(entry) == source && entry.name.to_lowercase().starts_with(query)
        })
}

fn command_suggestion_indices(registry: &CommandRegistry, query: &str) -> Vec<usize> {
    COMMAND_SOURCES
        .into_iter()
        .flat_map(|source| matching_commands(registry, query, source).map(|(index, _)| index))
        .collect()
}

fn command_suggestion_scroll_index(
    registry: &CommandRegistry,
    query: &str,
    selected: usize,
) -> Option<usize> {
    let mut item_index = 0;
    for source in COMMAND_SOURCES {
        let mut has_heading = false;
        for (index, _) in matching_commands(registry, query, source) {
            if !has_heading {
                item_index += 1;
                has_heading = true;
            }
            if index == selected {
                return Some(item_index);
            }
            item_index += 1;
        }
    }
    None
}

fn command_source(entry: &CommandEntry) -> &'static str {
    match (entry.kind, entry.scope) {
        (CommandKind::BuiltIn, _) => "Built in",
        (CommandKind::Custom, Some(CommandScope::Project)) => "Project commands",
        (CommandKind::Custom, _) => "User commands",
        (CommandKind::Skill, Some(CommandScope::Project)) => "Project skills",
        (CommandKind::Skill, Some(CommandScope::User)) => "User skills",
        (CommandKind::Skill, None) => "Hull skills",
    }
}

#[cfg(test)]
mod tests;
