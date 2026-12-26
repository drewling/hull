//! The Instructions page: the prompts a person edits, one row open at a time, and what a seat
//! receives.

mod seat_blocks;

use std::collections::HashMap;

use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable as _,
    input::{InputEvent, TextareaState},
};
use hull_runtime::{Prompt, PromptId, RetiredEdit};

use crate::components::{
    ActionSize, ActionVariant, DisclosureChevron, action_button, instructions_error,
    instructions_textarea, segmented_control, settings_group, settings_page, settings_row_box,
    settings_row_text,
};
use crate::hull_row::HullRow;
use crate::runtime_data::{RuntimeHostData, instructions::InstructionsError};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};

const EDITOR_MIN_HEIGHT: f32 = 150.0;
/// The window height the editor leaves to the titlebar, page header and the rows around it.
const EDITOR_PAGE_CHROME: f32 = 590.0;
const ALSO_INCLUDED: &str = "Also included: AGENTS.md and CLAUDE.md in each project folder. Add another file with @ and its path, such as @~/.claude/CLAUDE.md.";
const PICKER_WIDTH: f32 = 280.0;
const VIEW_SWITCH_WIDTH: f32 = 360.0;
/// The prompts shown directly; the rest sit under Advanced.
const MAIN_PROMPTS: [PromptId; 4] = [
    PromptId::Instructions,
    PromptId::HullChat,
    PromptId::ProjectLead,
    PromptId::Seat,
];

/// A row that opens what is under it, in a Settings group.
fn disclosure_row(
    id: impl Into<gpui::SharedString>,
    title: &str,
    meta: Option<&str>,
    open: bool,
    detail: Option<String>,
    cx: &gpui::App,
) -> HullRow {
    let theme = cx.hull_theme();
    let id = id.into();
    let label = match &detail {
        Some(detail) => format!("{title}, {detail}"),
        None => title.to_owned(),
    };
    settings_row_box(HullRow::new(id.clone()).focusable())
        .accessibility_label(label)
        .child(DisclosureChevron::new(
            gpui::SharedString::from(format!("{id}-chevron")),
            open,
            META_SIZE,
        ))
        .child(settings_row_text(
            title.to_owned(),
            meta.map(str::to_owned),
            cx,
        ))
        .children(detail.map(|detail| {
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(detail)
        }))
}

pub(super) struct InstructionsView {
    window: gpui::AnyWindowHandle,
    data: Option<RuntimeHostData>,
    editor: Entity<TextareaState>,
    prompts: Vec<Prompt>,
    retired: Vec<RetiredEdit>,
    /// The prompt the editor holds.
    selected: PromptId,
    open: bool,
    advanced: bool,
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
            retired: Vec::new(),
            selected: PromptId::Instructions,
            open: true,
            advanced: false,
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
            // The notice goes once the files it names are gone.
            let value = self.editor.read(cx).value();
            if !self.retired.is_empty() && !self.busy && value.as_ref() == self.saved_text() {
                self.reload(cx);
            }
            // Seats and their files may have changed since the page was last open.
            self.load_seats(cx);
            return;
        }
        self.data = data;
        self.prompts.clear();
        self.retired.clear();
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
                            this.prompts = prompts.listed;
                            this.retired = prompts.retired;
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
        self.open = true;
        self.advanced |= !MAIN_PROMPTS.contains(&id);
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

    fn toggle_prompt(&mut self, id: PromptId, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == id {
            self.open = !self.open;
            cx.notify();
        } else {
            self.select(id, window, cx);
        }
    }

    fn prompt_rows(
        &self,
        group: gpui::Div,
        main: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        self.prompts
            .iter()
            .filter(|prompt| MAIN_PROMPTS.contains(&prompt.id) == main)
            .fold(group, |group, prompt| {
                let id = prompt.id;
                let open = self.open && self.selected == id;
                let row = disclosure_row(
                    format!("prompt-{id:?}"),
                    prompt.title,
                    Some(prompt.sent),
                    open,
                    prompt.edited.as_ref().map(|_| "Edited".to_owned()),
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_prompt(id, window, cx);
                }));
                let editor = open.then(|| self.render_editor(window, cx));
                let row = div()
                    .w_full()
                    .debug_selector(move || format!("prompt-{id:?}"))
                    .child(row);
                group.child(row).children(editor)
            })
    }

    fn retired_notice(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let first = self.retired.first()?.path.clone();
        let names = self
            .retired
            .iter()
            .map(|edit| edit.title)
            .collect::<Vec<_>>()
            .join(", ");
        let edits = if self.retired.len() == 1 {
            "edit"
        } else {
            "edits"
        };
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(spacing::SM))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().text_muted)
                        .child(format!(
                            "Hull no longer uses your {edits} of {names}. Copy what you still want into an instruction below."
                        )),
                )
                .child(
                    action_button(
                        "show-retired-edit",
                        ActionVariant::Default,
                        ActionSize::Default,
                    )
                    .label("Show file")
                    .on_click(move |_, _, cx| cx.reveal_path(&first)),
                ),
        )
    }

    fn error_line(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ready = !self.prompts.is_empty();
        let message = match self.error? {
            InstructionsError::Changed => {
                "These instructions changed elsewhere. Reload to see them."
            }
            InstructionsError::TooLarge => "Instructions are over 1 MiB.",
            InstructionsError::Failed if !ready => "Couldn’t read the instructions.",
            InstructionsError::Failed => "Couldn’t save the instructions.",
        };
        let can_reload = !ready || self.error == Some(InstructionsError::Changed);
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
        Some(instructions_error("instructions-error", message, reload, cx).into_any_element())
    }

    fn render_list(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let body = div().w_full().flex().flex_col().gap(px(spacing::SM));
        if self.prompts.is_empty() {
            return body.children(self.error_line(cx));
        }
        let advanced = disclosure_row(
            "advanced-prompts",
            "Advanced",
            None,
            self.advanced,
            None,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.advanced = !this.advanced;
            cx.notify();
        }));
        let main = self.prompt_rows(settings_group(cx), true, window, cx);
        let rest = settings_group(cx).child(advanced);
        let rest = if self.advanced {
            self.prompt_rows(rest, false, window, cx)
        } else {
            rest
        };
        body.children(self.retired_notice(cx))
            .child(main)
            .child(rest)
    }

    fn render_editor(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let prompt = self.prompt(self.selected);
        let ready = self.data.is_some() && prompt.is_some();
        let unchanged = self.editor.read(cx).value().as_ref() == self.saved_text();
        let can_undo = self.can_undo(cx);
        let can_reset = can_undo || prompt.is_some_and(|prompt| prompt.edited.is_some());
        let height =
            (f32::from(window.viewport_size().height) - EDITOR_PAGE_CHROME).max(EDITOR_MIN_HEIGHT);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::XS))
            .pb(px(spacing::XS))
            .child(instructions_textarea(
                &self.editor,
                prompt.map_or("Instructions", |prompt| prompt.title),
                !ready || self.busy,
                height,
            ))
            .children(self.error_line(cx))
            .child(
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
                        .on_click(cx.listener(|this, _, window, cx| this.reset_or_undo(window, cx)))
                    }))
                    .children((ready && !unchanged).then(|| {
                        action_button(
                            "save-instructions",
                            ActionVariant::Primary,
                            ActionSize::Default,
                        )
                        .label("Save")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            // Save goes once nothing is left to save; typing carries on.
                            this.editor
                                .update(cx, |editor, cx| editor.focus(window, cx));
                            let text = this.editor.read(cx).value().to_string();
                            this.save(text, cx);
                        }))
                    })),
            )
            .when(self.selected == PromptId::Instructions, |body| {
                body.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(ALSO_INCLUDED),
                )
            })
    }
}

impl Render for InstructionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.data.is_none() {
            div()
                .text_color(cx.hull_theme().text_muted)
                .child("Connect Hull to edit its instructions.")
        } else {
            let tabs = segmented_control(
                "instructions-view",
                ["Edit", "What a seat receives"]
                    .map(|label| (label.into(), label.into_any_element())),
                usize::from(self.seats.shown),
                false,
                |this: &mut Self, index, _, cx| {
                    this.seats.shown = index == 1;
                    this.load_seats(cx);
                    cx.notify();
                },
                window,
                cx,
            )
            .w(px(VIEW_SWITCH_WIDTH));
            let view = if self.seats.shown {
                self.render_seat(cx)
            } else {
                self.render_list(window, cx)
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::LG))
                .child(tabs)
                .child(view)
        };
        settings_page("Instructions", "What Hull tells its agents.", None, cx).child(body)
    }
}

#[cfg(test)]
mod tests;
