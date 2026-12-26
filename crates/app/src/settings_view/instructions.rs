//! The Instructions page: every prompt Hull sends, edited one at a time, and what a seat receives.

mod seat_blocks;

use std::collections::HashMap;

use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _,
    input::{InputEvent, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use hull_runtime::{Prompt, PromptGroup, PromptId};

use crate::components::{
    ActionSize, ActionVariant, action_button, instructions_error, instructions_textarea,
    select_trigger, settings_page,
};
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

const EDITOR_MIN_HEIGHT: f32 = 150.0;
/// The window height the editor leaves to the titlebar, page header and the rows around it.
const EDITOR_PAGE_CHROME: f32 = 393.0;
const PICKER_WIDTH: f32 = 280.0;
const MENU_MAX_HEIGHT: f32 = 440.0;

fn group_title(group: PromptGroup) -> &'static str {
    match group {
        PromptGroup::Yours => "Yours",
        PromptGroup::EveryTurn => "Every turn",
        PromptGroup::WhenNeeded => "When needed",
        PromptGroup::Guides => "Guides",
        PromptGroup::Fixed => "Fixed",
    }
}

fn menu_label(prompt: &Prompt) -> String {
    match prompt.edited {
        Some(_) => format!("{}  ·  Edited", prompt.title),
        None => prompt.title.to_owned(),
    }
}

pub(super) struct InstructionsView {
    window: gpui::AnyWindowHandle,
    data: Option<RuntimeHostData>,
    editor: Entity<TextareaState>,
    prompts: Vec<Prompt>,
    selected: PromptId,
    /// Unsaved text of prompts switched away from.
    drafts: HashMap<PromptId, String>,
    error: Option<InstructionsError>,
    busy: bool,
    /// What "Reset to default" removed, offered back until that editor changes.
    reset: Option<(PromptId, String)>,
    task: Option<Task<()>>,
    seats: seat_blocks::SeatBlocks,
    _editor_events: Subscription,
}

impl InstructionsView {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let events = cx.subscribe(&editor, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                if matches!(
                    this.error,
                    Some(InstructionsError::TooLarge | InstructionsError::Failed)
                ) && !this.prompts.is_empty()
                {
                    this.error = None;
                }
                cx.notify();
            }
        });
        Self {
            window: window.window_handle(),
            data: None,
            editor,
            prompts: Vec::new(),
            selected: PromptId::Instructions,
            drafts: HashMap::new(),
            error: None,
            busy: false,
            reset: None,
            task: None,
            seats: seat_blocks::SeatBlocks::default(),
            _editor_events: events,
        }
    }

    pub(super) fn set_data(&mut self, data: Option<RuntimeHostData>, cx: &mut Context<Self>) {
        let same_host = self
            .data
            .as_ref()
            .zip(data.as_ref())
            .is_some_and(|(current, next)| current.same_host(next));
        if same_host {
            // Seats and their files may have changed since the page was last open.
            self.load_seats(cx);
            return;
        }
        self.data = data;
        self.prompts.clear();
        self.drafts.clear();
        self.error = None;
        self.reset = None;
        self.seats.clear();
        self.reload(cx);
        self.load_seats(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.error = None;
        let Some(data) = self.data.clone() else {
            self.busy = false;
            cx.notify();
            return;
        };
        self.busy = true;
        let handle = self.window;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.prompts().await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.task = None;
                    match result {
                        Ok(prompts) => {
                            this.prompts = prompts;
                            this.drafts.remove(&this.selected);
                            this.show_selected(window, cx);
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn prompt(&self, id: PromptId) -> Option<&Prompt> {
        self.prompts.iter().find(|prompt| prompt.id == id)
    }

    fn saved_text(&self) -> &str {
        self.prompt(self.selected).map_or("", Prompt::text)
    }

    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .drafts
            .get(&self.selected)
            .map_or_else(|| self.saved_text(), String::as_str)
            .to_owned();
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }

    fn select(&mut self, id: PromptId, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().to_string();
        if value == self.saved_text() {
            self.drafts.remove(&self.selected);
        } else {
            self.drafts.insert(self.selected, value);
        }
        self.selected = id;
        self.error = None;
        self.show_selected(window, cx);
        cx.notify();
    }

    /// Saves `text`; blank or shipped text removes the edit.
    fn save(&mut self, text: String, cx: &mut Context<Self>) {
        let (Some(data), Some(prompt)) = (self.data.clone(), self.prompt(self.selected)) else {
            return;
        };
        let id = prompt.id;
        // The shipped text comes back into the editor; a saved edit stays as typed.
        let restore = text.trim().is_empty() || text.trim_end() == prompt.default.trim_end();
        let revision = prompt.revision.clone();
        self.busy = true;
        self.error = None;
        let handle = self.window;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.save_prompt(id, text, revision).await;
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.task = None;
                    match result {
                        Ok(saved) => {
                            if let Some(prompt) = this.prompts.iter_mut().find(|p| p.id == id) {
                                *prompt = saved;
                            }
                            this.drafts.remove(&id);
                            if restore && this.selected == id {
                                this.show_selected(window, cx);
                            }
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn reset_or_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_undo(cx)
            && let Some((_, previous)) = self.reset.take()
        {
            self.editor.update(cx, |editor, cx| {
                editor.set_value(previous.clone(), window, cx)
            });
            self.save(previous, cx);
        } else {
            let current = self.editor.read(cx).value().to_string();
            self.reset = Some((self.selected, current));
            self.save(String::new(), cx);
        }
    }

    fn can_undo(&self, cx: &gpui::App) -> bool {
        self.reset
            .as_ref()
            .is_some_and(|(id, _)| *id == self.selected)
            && self
                .prompt(self.selected)
                .is_some_and(|prompt| prompt.edited.is_none())
            && self.editor.read(cx).value().as_ref() == self.saved_text()
    }

    fn picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = self.prompt(self.selected).map(menu_label);
        let label = label.unwrap_or_default();
        let entries: Vec<_> = PromptGroup::ALL
            .into_iter()
            .map(|group| {
                let prompts = self
                    .prompts
                    .iter()
                    .filter(|prompt| prompt.id.group() == group)
                    .map(|prompt| (prompt.id, menu_label(prompt)))
                    .collect::<Vec<_>>();
                (group_title(group), prompts)
            })
            .collect();
        let (selected, view) = (self.selected, cx.weak_entity());
        select_trigger("prompt-picker", self.prompts.is_empty(), cx)
            .label(label.clone())
            .w(px(PICKER_WIDTH))
            .accessibility_label(format!("Prompt: {label}"))
            .disabled(self.prompts.is_empty() || self.busy)
            .dropdown_menu(move |menu, _, _| {
                let menu = menu
                    .min_w(px(PICKER_WIDTH))
                    .max_h(px(MENU_MAX_HEIGHT))
                    .scrollable(true);
                entries.iter().fold(menu, |menu, (title, prompts)| {
                    prompts
                        .iter()
                        .fold(menu.label(*title), |menu, (id, label)| {
                            let (view, id) = (view.clone(), *id);
                            menu.item(
                                PopupMenuItem::new(label.clone())
                                    .checked(id == selected)
                                    .on_click(move |_, window, cx| {
                                        view.update(cx, |view, cx| view.select(id, window, cx))
                                            .ok();
                                    }),
                            )
                        })
                })
            })
    }

    fn render_editor(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let prompt = self.prompt(self.selected);
        let ready = self.data.is_some() && prompt.is_some();
        let fixed = prompt.and_then(|prompt| prompt.locked);
        let unchanged = self.editor.read(cx).value().as_ref() == self.saved_text();
        let can_undo = self.can_undo(cx);
        let can_reset = can_undo || prompt.is_some_and(|prompt| prompt.edited.is_some());
        let height =
            (f32::from(window.viewport_size().height) - EDITOR_PAGE_CHROME).max(EDITOR_MIN_HEIGHT);
        let message = self.error.map(|error| match error {
            InstructionsError::Changed => {
                "These instructions changed elsewhere. Reload to see them."
            }
            InstructionsError::TooLarge => "Instructions are over 1 MiB.",
            InstructionsError::Failed if !ready => "Couldn’t read the instructions.",
            InstructionsError::Failed => "Couldn’t save the instructions.",
        });
        let can_reload = !ready || self.error == Some(InstructionsError::Changed);
        let note = |text: String| {
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(text)
        };
        let picker = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::XXS))
            .child(self.picker(cx))
            .children(prompt.map(|prompt| note(prompt.sent.to_owned())));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(picker)
            .child(instructions_textarea(
                &self.editor,
                prompt.map_or("Instructions", |prompt| prompt.title),
                !ready || self.busy || fixed.is_some(),
                height,
            ))
            .when_some(message, |body, message| {
                let reload = can_reload.then(|| {
                    action_button(
                        "reload-instructions",
                        ActionVariant::Default,
                        ActionSize::Default,
                    )
                    .label("Reload")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                    .into_any_element()
                });
                body.child(instructions_error(
                    "instructions-error",
                    message,
                    reload,
                    cx,
                ))
            })
            .map(|body| match fixed {
                Some(reason) => body.child(note(format!("Fixed. {reason}"))),
                None => body.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(spacing::XS))
                        .children(can_reset.then(|| {
                            action_button(
                                "use-default-instructions",
                                ActionVariant::Default,
                                ActionSize::Default,
                            )
                            .label(if can_undo {
                                "Undo reset"
                            } else {
                                "Reset to default"
                            })
                            .disabled(!ready || self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.reset_or_undo(window, cx)),
                            )
                        }))
                        .children((ready && !unchanged).then(|| {
                            action_button(
                                "save-instructions",
                                ActionVariant::Primary,
                                ActionSize::Default,
                            )
                            .label("Save")
                            .disabled(self.busy)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    // Save goes once nothing is left to save; typing carries on.
                                    this.editor
                                        .update(cx, |editor, cx| editor.focus(window, cx));
                                    let text = this.editor.read(cx).value().to_string();
                                    this.save(text, cx);
                                },
                            ))
                        })),
                ),
            })
            .when(self.selected == PromptId::Instructions, |body| {
                body.child(note(
                    "Also included: AGENTS.md and CLAUDE.md in each project folder. Add another file with @ and its path, such as @~/.claude/CLAUDE.md."
                        .to_owned(),
                ))
            })
    }

    /// One of the two views; the one shown reads as a raised tab.
    fn view_tab(
        &self,
        id: &'static str,
        label: &'static str,
        seat: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let variant = if self.seats.shown == seat {
            ActionVariant::Default
        } else {
            ActionVariant::Plain
        };
        action_button(id, variant, ActionSize::Default)
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.seats.shown = seat;
                this.load_seats(cx);
                cx.notify();
            }))
    }
}

impl Render for InstructionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.data.is_none() {
            div()
                .text_color(cx.hull_theme().text_muted)
                .child("Connect Hull to edit its instructions.")
        } else {
            let tabs = div()
                .flex()
                .gap(px(spacing::XXS))
                .child(self.view_tab("instructions-edit", "Edit", false, cx))
                .child(self.view_tab("instructions-seat", "What a seat receives", true, cx));
            let view = if self.seats.shown {
                self.render_seat(cx)
            } else {
                self.render_editor(window, cx)
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::LG))
                .child(tabs)
                .child(view)
        };
        settings_page(
            "Instructions",
            "Everything Hull tells its agents.",
            None,
            cx,
        )
        .child(body)
    }
}

#[cfg(test)]
mod tests;
