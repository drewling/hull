use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Focusable, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px, svg,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ElementExt as _, FocusableExt as _, Icon, button::Button};
use gpui_kit::TestSupportExt;
use hull_runtime::commands::{CommandEntry, CommandKind, CommandRegistry, is_file_mention_start};

use crate::components::MenuStyle as _;
use crate::theme::{ActiveHullTheme as _, ICON_SIZE, META_SIZE, spacing};

use super::SeatView;
use crate::command_origin::{CommandOrigin, other_definitions_hint};

pub(super) type CommandRowFocus = (gpui::FocusHandle, std::rc::Rc<std::cell::Cell<bool>>);

const COMMAND_MENU_WIDTH: f32 = 360.0;
const COMMAND_MENU_MAX_HEIGHT: f32 = 398.0;
const COMMAND_MENU_NAME_WIDTH: f32 = 96.0;

pub(crate) fn command_footer_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new(
            "escape",
            gpui_component::input::Escape,
            Some("CommandSuggestions"),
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

/// Commands run only from the start of a message; a later `/word` can only name a skill.
fn skills_only(text: &str, word_start: usize) -> bool {
    text.get(..word_start)
        .is_some_and(|before| !before.trim().is_empty())
}

impl SeatView {
    /// The `/word` the cursor ends, outside the chips already picked: its byte range and its name
    /// so far, in lowercase.
    fn slash_word(&self, cx: &gpui::App) -> Option<(std::ops::Range<usize>, String)> {
        let editor = self.editor.read(cx);
        let (range, name) = word_query(&editor.value(), editor.cursor(), '/')?;
        (!editor
            .tokens()
            .iter()
            .any(|chip| chip.range().contains(&range.start)))
        .then(|| (range, name.to_lowercase()))
    }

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
            || self.slash_word(cx).map(|(_, query)| query).as_ref() != Some(&error.query)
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
                    crate::components::toast_retry("command-discovery-retry").on_click(
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                let text = view.editor.read(cx).value();
                                if view.active
                                    && view.target == target
                                    && view.command_task.is_none()
                                    && view.command_dismissed.as_deref() != Some(text.as_str())
                                    && !view.transcript.read(cx).is_initial_hull_history_pending()
                                    && view.slash_word(cx).map(|(_, query)| query).as_ref()
                                        == Some(&query)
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
        self.update_file_mentions(cx);
        let Some((_, query)) = self.slash_word(cx) else {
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
        if self.command_dismissed.as_deref() == Some(text.as_str()) {
            return None;
        }
        let (panel, footer) = match self.file_mention(cx) {
            Some((_, query)) => (self.render_file_mention_panel(&query, window, cx)?, None),
            None => {
                let (range, query) = self.slash_word(cx)?;
                if self.command_task.is_some() {
                    return None;
                }
                let Ok(registry) = self.command_registry.as_ref()? else {
                    return None;
                };
                let skills_only = skills_only(&text, range.start);
                let indices = command_suggestion_indices(registry, &query, skills_only);
                // Mid-message, a word that names no skill is only text.
                if skills_only && indices.is_empty() {
                    return None;
                }
                let panel =
                    self.render_command_panel(registry, &query, &indices, &text, window, cx);
                (panel, Some(self.render_command_footer(&text, cx)))
            }
        };
        Some(
            crate::components::composer_menu_shell("seat-command-suggestions", window, cx)
                .key_context("CommandSuggestions")
                .on_action(
                    cx.listener(|this, _: &gpui_component::input::Escape, window, cx| {
                        if this.handle_command_suggestion_action(
                            CommandSuggestionKeyAction::Escape,
                            window,
                            cx,
                        ) {
                            this.focus_composer(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }),
                )
                .max_h(px(COMMAND_MENU_MAX_HEIGHT))
                .map(|shell| {
                    crate::components::popup_fallback_scroll(shell, &self.command_fallback)
                })
                .w(px(COMMAND_MENU_WIDTH))
                .max_w_full()
                .min_h_0()
                .child(panel)
                .children(footer),
        )
    }

    /// The scrolling list both popups fill, sized to leave room for a footer row.
    fn suggestion_list(&self) -> gpui::Stateful<gpui::Div> {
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
        div()
            .id("seat-command-list")
            .w_full()
            .min_h_0()
            .when(!fallback, |list| {
                list.max_h(
                    (px(COMMAND_MENU_MAX_HEIGHT) - px(crate::theme::CONTROL_HEIGHT + spacing::XS))
                        .max(px(0.)),
                )
                .overflow_y_scroll()
                .track_scroll(&self.command_scroll)
            })
            .when(fallback, |list| list.flex_none())
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
    }

    fn suggestion_heading(
        label: &'static str,
        follows_rows: bool,
        cx: &Context<Self>,
    ) -> impl gpui::IntoElement {
        div()
            .id(format!("command-heading-{label}"))
            .role(gpui::Role::Heading)
            .aria_label(label)
            .pl(px(spacing::COMPACT))
            .when(follows_rows, |heading| heading.mt(px(spacing::COMPACT)))
            .text_size(px(crate::theme::LABEL_SIZE))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(cx.hull_theme().text_faint)
            .child(label)
            .test_support()
    }

    fn suggestion_status(
        id: &'static str,
        message: String,
        cx: &Context<Self>,
    ) -> impl gpui::IntoElement {
        crate::components::composer_menu_row(false, cx)
            .id(id)
            .role(gpui::Role::Status)
            .aria_label(message.clone())
            .h_auto()
            .min_h(px(crate::theme::CONTROL_HEIGHT))
            .px(px(spacing::COMPACT))
            .child(message)
            .test_support()
    }

    /// Wraps a row so keyboard selection and focus keep it scrolled into view.
    fn suggestion_item(
        &self,
        index: usize,
        highlighted: bool,
        row: Button,
        cx: &mut Context<Self>,
    ) -> impl gpui::IntoElement {
        let (scroll, active) = self.command_fallback.clone();
        let (focus, was_focused) = self
            .command_row_focus
            .borrow_mut()
            .entry(index)
            .or_insert_with(|| (cx.focus_handle(), Default::default()))
            .clone();
        let focus_scroll = if active.get() {
            scroll.clone()
        } else {
            self.command_scroll.clone()
        };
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
                self.command_reveal_pending.clone(),
            ))
            .child(row)
    }

    /// A popup row: the name column, a dim description and the Return glyph when selected.
    fn suggestion_row(
        id: impl Into<gpui::ElementId>,
        name: String,
        description: String,
        selected: bool,
        cx: &Context<Self>,
    ) -> Button {
        gpui_component::button::Button::new(id)
            .ghost()
            .w_full()
            .h(px(crate::theme::CONTROL_HEIGHT))
            .menu_row_style()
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
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(META_SIZE))
                            .text_color(cx.hull_theme().text_muted)
                            .truncate()
                            .child(description),
                    )
                    .when(selected, |row| {
                        row.child(
                            svg()
                                .path("icons/corner-down-left.svg")
                                .size(px(ICON_SIZE))
                                .flex_shrink_0()
                                .text_color(cx.hull_theme().text_faint),
                        )
                    }),
            )
    }

    /// The `@` mention the cursor ends in a project seat's draft: its byte range and query.
    fn file_mention(&self, cx: &gpui::App) -> Option<(std::ops::Range<usize>, String)> {
        self.project_seat.as_ref()?;
        let editor = self.editor.read(cx);
        word_query(&editor.value(), editor.cursor(), '@')
    }

    /// Lists the project's files once while an `@` mention is open, and forgets them after it.
    fn update_file_mentions(&mut self, cx: &mut Context<Self>) {
        let project = self
            .file_mention(cx)
            .and(self.project_seat.as_ref())
            .map(|(data, _)| data.clone());
        let seat = self.target.seat;
        let Some(project) = project else {
            self.file_mention_task = None;
            self.project_files = None;
            return;
        };
        if self.file_mention_task.is_some() || self.project_files.is_some() {
            return;
        }
        self.file_mention_task = Some(cx.spawn(async move |this, cx| {
            let files = project.project_files(seat).await.map(std::rc::Rc::new);
            // A released seat view no longer needs the file list.
            this.update(cx, |view, cx| {
                view.file_mention_task = None;
                view.project_files = Some(files);
                cx.notify();
            })
            .ok();
        }));
    }

    fn render_file_mention_panel(
        &self,
        query: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if self.file_mention_task.is_some() {
            return None;
        }
        let mut panel = self.suggestion_list();
        let files = match self.project_files.as_ref()? {
            Ok(files) => files.clone(),
            Err(error) => {
                return Some(panel.child(Self::suggestion_status(
                    "file-mention-error",
                    format!("Couldn’t list project files: {error}"),
                    cx,
                )));
            }
        };
        let indices = file_mention_indices(&files.paths, query);
        if indices.is_empty() {
            return Some(panel.child(Self::suggestion_status(
                "file-mention-no-matches",
                if files.incomplete { format!("No matches for “{query}” in the files scanned. You can type the path directly.") } else { format!("No project files match “{query}”") },
                cx,
            )));
        }
        panel = panel.child(Self::suggestion_heading("Project files", false, cx));
        let selected = self.selected_suggestion(&indices);
        let draft = self.editor.read(cx).value().to_string();
        let focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        for index in indices {
            let Some(path) = files.paths.get(index) else {
                continue;
            };
            let highlighted = focused && selected == Some(index);
            let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
            let accessibility_label = if highlighted {
                format!("{path}, selected")
            } else {
                path.clone()
            };
            let rendered_draft = draft.clone();
            let target = self.target;
            let row = Self::suggestion_row(
                ("file-mention", index),
                name.to_owned(),
                directory.to_owned(),
                highlighted,
                cx,
            )
            .accessibility_label(accessibility_label)
            .tooltip(path.clone())
            .on_click(cx.listener(move |view, _, window, cx| {
                let current = view.editor.read(cx).value();
                if view.active
                    && view.target == target
                    && current.as_str() == rendered_draft
                    && view.command_dismissed.as_deref() != Some(current.as_str())
                    && let Some((range, _)) = view.file_mention(cx)
                    && let Some(Ok(files)) = view.project_files.clone()
                    && let Some(path) = files.paths.get(index)
                {
                    view.insert_file_mention(range, &files.mention(path), window, cx);
                }
            }));
            panel = panel.child(self.suggestion_item(index, highlighted, row, cx));
        }
        if files.incomplete {
            panel = panel.child(Self::suggestion_status(
                "file-mention-incomplete",
                "Some project files could not be scanned.".to_owned(),
                cx,
            ));
        }
        Some(panel)
    }

    /// Replaces `@query` with the plain path and a space to keep typing.
    fn insert_file_mention(
        &mut self,
        range: std::ops::Range<usize>,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            let spaced = editor
                .value()
                .get(range.end..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace));
            editor.set_selected_range(range, cx);
            editor.replace(
                if spaced {
                    path.to_owned()
                } else {
                    format!("{path} ")
                },
                window,
                cx,
            );
        });
        self.focus_composer(window, cx);
    }

    fn render_command_panel(
        &self,
        registry: &CommandRegistry,
        query: &str,
        indices: &[usize],
        text: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut panel = self.suggestion_list();
        let selected = self.selected_suggestion(indices);
        let mut previous = None;
        for &index in indices {
            let Some(entry) = registry.entries().get(index) else {
                continue;
            };
            let source = CommandOrigin::of(entry);
            if previous != Some(source) {
                panel = panel.child(Self::suggestion_heading(
                    source.heading(),
                    previous.is_some(),
                    cx,
                ));
                previous = Some(source);
            }
            let highlighted =
                selected == Some(index) && self.editor.read(cx).focus_handle(cx).is_focused(window);
            let row =
                Self::render_command_entry(index, entry, highlighted, (text, self.target), cx);
            panel = panel.child(self.suggestion_item(index, highlighted, row, cx));
        }
        if indices.is_empty() {
            panel = panel.child(Self::suggestion_status(
                "command-no-matches",
                format!("No commands or skills match “{query}”"),
                cx,
            ));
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
        panel
    }

    fn render_command_footer(
        &self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let fallback = self.command_fallback.1.get();
        let manage_skills = gpui_component::button::Button::new("manage-skills").ghost();
        let target = self.target;
        let rendered_draft = text.to_string();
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
                    .accessibility_label("Manage skills")
                    .menu_row_style()
                    .focus_ring(false)
                    .focus(|style| crate::components::composer_menu_row_focus(style, cx))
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
                                    .text_color(cx.hull_theme().text_muted),
                            )
                            .child("Manage skills…"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let current = this.editor.read(cx).value();
                        if this.active
                            && this.target == target
                            && current.as_str() == rendered_draft.as_str()
                            && this.command_dismissed.as_deref() != Some(current.as_str())
                            && this.command_task.is_none()
                            && this.command_registry.is_some()
                            && !this.transcript.read(cx).is_initial_hull_history_pending()
                        {
                            window.dispatch_action(Box::new(super::OpenSkillsSettings), cx);
                        }
                    })),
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
        let source = CommandOrigin::of(entry).label();
        let also = other_definitions_hint(entry);
        let mut label = format!("/{} · {} · {}", entry.name, source, entry.description);
        if let Some(also) = &also {
            label = format!("{label} · {also}");
        }
        let accessibility_label = if selected {
            format!("{label}, selected")
        } else {
            label.clone()
        };
        let source_path = entry.source.as_ref().map_or_else(
            || "Hull built-in".to_owned(),
            |path| path.display().to_string(),
        );
        Self::suggestion_row(
            format!("seat-command-suggestion-{target:?}-{index}"),
            format!("/{}", entry.name),
            entry.description.clone(),
            selected,
            cx,
        )
        .accessibility_label(accessibility_label)
        .tooltip(match &also {
            Some(also) => format!("/{} · {source_path} · {also}", entry.name),
            None => format!("/{} · {source_path}", entry.name),
        })
        .on_click(cx.listener(move |view, _, window, cx| {
            let current = view.editor.read(cx).value();
            let eligible = view.active
                && view.target == target
                && current.as_str() == rendered_draft
                && !view.transcript.read(cx).is_initial_hull_history_pending()
                && view.command_task.is_none()
                && view.command_dismissed.as_deref() != Some(current.as_str());
            let word = view.slash_word(cx).filter(|(range, query)| {
                view.command_registry
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .is_some_and(|registry| {
                        let skills_only = skills_only(&current, range.start);
                        command_suggestion_indices(registry, query, skills_only)
                            .into_iter()
                            .any(|index| registry.entries().get(index) == Some(&rendered_entry))
                    })
            });
            if eligible && let Some((range, _)) = word {
                view.select_command_suggestion(range, &rendered_entry.name, window, cx);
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
        if self.transcript.read(cx).is_initial_hull_history_pending()
            || self.command_dismissed.as_deref() == Some(text.as_str())
        {
            return false;
        }
        if let Some((range, query)) = self.file_mention(cx) {
            return self.handle_file_mention_action(action, range, &query, text, window, cx);
        }
        let Some((range, query)) = self.slash_word(cx) else {
            return false;
        };
        if self.command_task.is_some() {
            return false;
        }
        let registry = self
            .command_registry
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let skills_only = skills_only(&text, range.start);
        let indices = registry.map_or_else(Vec::new, |registry| {
            command_suggestion_indices(registry, &query, skills_only)
        });
        // No menu shows mid-message without a skill to offer, so the keys stay the editor's.
        if skills_only && indices.is_empty() {
            return false;
        }
        match action {
            CommandSuggestionKeyAction::Escape => {
                self.dismiss_suggestions(text, cx);
                true
            }
            CommandSuggestionKeyAction::MoveUp | CommandSuggestionKeyAction::MoveDown => {
                let Some((registry, selected)) = registry.zip(self.next_suggestion(
                    matches!(action, CommandSuggestionKeyAction::MoveDown),
                    &indices,
                )) else {
                    return false;
                };
                let scroll_index = command_suggestion_scroll_index(registry, &indices, selected);
                self.select_suggestion(selected, scroll_index, cx);
                true
            }
            CommandSuggestionKeyAction::Enter {
                secondary: false,
                shift: false,
            } if self.command_registry.is_some() => {
                let name = self
                    .selected_suggestion(&indices)
                    .and_then(|selected| registry?.entries().get(selected))
                    .map(|entry| entry.name.clone());
                // Enter belongs to the visible menu, even when it has no choice to insert.
                if let Some(name) = name {
                    self.select_command_suggestion(range, &name, window, cx);
                }
                true
            }
            _ => false,
        }
    }

    fn handle_file_mention_action(
        &mut self,
        action: CommandSuggestionKeyAction,
        range: std::ops::Range<usize>,
        query: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.file_mention_task.is_some() {
            return false;
        }
        let Some(files) = self.project_files.as_ref() else {
            return false;
        };
        let files = files.clone().unwrap_or_default();
        let indices = file_mention_indices(&files.paths, query);
        match action {
            CommandSuggestionKeyAction::Escape => {
                self.dismiss_suggestions(text, cx);
                true
            }
            CommandSuggestionKeyAction::MoveUp | CommandSuggestionKeyAction::MoveDown => {
                let Some(selected) = self.next_suggestion(
                    matches!(action, CommandSuggestionKeyAction::MoveDown),
                    &indices,
                ) else {
                    return false;
                };
                // The heading is the list's first item.
                let scroll_index = indices
                    .iter()
                    .position(|index| *index == selected)
                    .map(|position| position + 1);
                self.select_suggestion(selected, scroll_index, cx);
                true
            }
            CommandSuggestionKeyAction::Enter {
                secondary: false,
                shift: false,
            } => {
                if let Some(path) = self
                    .selected_suggestion(&indices)
                    .and_then(|selected| files.paths.get(selected))
                {
                    self.insert_file_mention(range, &files.mention(path), window, cx);
                }
                true
            }
            CommandSuggestionKeyAction::Enter { .. } => false,
        }
    }

    fn dismiss_suggestions(&mut self, text: String, cx: &mut Context<Self>) {
        self.command_dismissed = Some(text);
        self.command_selected_index = None;
        cx.notify();
    }

    /// The highlighted row: the one the arrows chose while it still matches, else the first.
    fn selected_suggestion(&self, indices: &[usize]) -> Option<usize> {
        self.command_selected_index
            .filter(|selected| indices.contains(selected))
            .or_else(|| indices.first().copied())
    }

    fn next_suggestion(&self, forward: bool, indices: &[usize]) -> Option<usize> {
        let current = self
            .command_selected_index
            .and_then(|selected| indices.iter().position(|index| *index == selected))
            .or_else(|| (!indices.is_empty()).then_some(0));
        indices
            .get(crate::list_nav::step_wrapping(
                current,
                indices.len(),
                forward,
            )?)
            .copied()
    }

    fn select_suggestion(
        &mut self,
        selected: usize,
        scroll_index: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.command_selected_index = Some(selected);
        if self.command_fallback.1.get() {
            self.command_reveal_pending.set(true);
        }
        if let Some(scroll_index) = scroll_index {
            self.command_scroll.scroll_to_item(scroll_index);
        }
        cx.notify();
    }

    /// Replaces the `/word` at `range` with a chip and a space to keep typing.
    fn select_command_suggestion(
        &mut self,
        range: std::ops::Range<usize>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.editor.update(cx, |editor, cx| {
            let label = format!("/{name}");
            let spaced = editor
                .value()
                .get(range.end..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace));
            let text = if spaced {
                label.clone()
            } else {
                format!("{label} ")
            };
            let token =
                gpui_component::input::InlineToken::new(label.clone(), text).with_label(label);
            editor
                .replace_range_with_token(range, token, window, cx)
                .is_ok()
        });
        if !inserted {
            return;
        }
        self.command_selected_index = None;
        self.command_scroll.scroll_to_item(0);
        self.focus_composer(window, cx);
        cx.notify();
    }
}

const FILE_MENTION_LIMIT: usize = 50;

/// The `@file` or `/name` word that ends at the cursor, when `sigil` starts a word and no space
/// follows it: its byte range from the sigil, and what comes after the sigil.
fn word_query(text: &str, cursor: usize, sigil: char) -> Option<(std::ops::Range<usize>, String)> {
    let before = text.get(..cursor)?;
    let at = before.rfind(sigil)?;
    let query = before.get(at + sigil.len_utf8()..)?;
    (is_file_mention_start(before, at) && !query.contains(char::is_whitespace))
        .then(|| (at..cursor, query.to_owned()))
}

/// Files whose name starts with the query come first, then names and then paths containing it.
/// Shorter paths lead each group, so a shallow `docs/release.md` precedes a deeper one.
fn file_mention_indices(files: &[String], query: &str) -> Vec<usize> {
    let query = query.as_bytes();
    let contains = |text: &str| {
        query.is_empty()
            || text
                .as_bytes()
                .windows(query.len())
                .any(|window| window.eq_ignore_ascii_case(query))
    };
    let mut ranked: Vec<_> = files
        .iter()
        .enumerate()
        .filter_map(|(index, path)| {
            let name = path.rsplit('/').next().unwrap_or(path);
            let rank = if name
                .as_bytes()
                .get(..query.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(query))
            {
                0
            } else if contains(name) {
                1
            } else if contains(path) {
                2
            } else {
                return None;
            };
            Some((rank, path.len(), path, index))
        })
        .collect();
    ranked.sort_unstable();
    ranked
        .into_iter()
        .take(FILE_MENTION_LIMIT)
        .map(|(.., index)| index)
        .collect()
}

fn command_suggestion_indices(
    registry: &CommandRegistry,
    query: &str,
    skills_only: bool,
) -> Vec<usize> {
    let mut groups = CommandOrigin::ORDER.map(|source| {
        let mut matches = registry
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, entry)| CommandOrigin::of(entry) == source)
            .filter(|(_, entry)| !skills_only || entry.kind == CommandKind::Skill)
            .filter_map(|(index, entry)| {
                crate::command_origin::command_score(&entry.name, &entry.description, query)
                    .map(|score| (score, index))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        matches
    });
    groups.sort_by_key(|group| std::cmp::Reverse(group.first().map(|(score, _)| *score)));
    groups
        .into_iter()
        .flatten()
        .map(|(_, index)| index)
        .collect()
}

fn command_suggestion_scroll_index(
    registry: &CommandRegistry,
    indices: &[usize],
    selected: usize,
) -> Option<usize> {
    let mut headings = 0;
    let mut previous = None;
    for (position, &index) in indices.iter().enumerate() {
        let source = CommandOrigin::of(registry.entries().get(index)?);
        if previous != Some(source) {
            headings += 1;
            previous = Some(source);
        }
        if index == selected {
            return Some(position + headings);
        }
    }
    None
}
