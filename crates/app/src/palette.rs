mod results;
mod rows;

use results::{
    Availability, append_prompt_command_diagnostics, append_prompt_command_retry,
    append_prompt_commands,
};
pub use results::{PaletteCommandId, PaletteResult, PaletteResultId, app_palette_results};
pub(crate) use results::{apply_keymap_shortcuts, label_match_ranges};
use rows::PaletteResults;

use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, ScrollStrategy, Styled, Subscription, Task, Window, WindowAppearance,
    div, px,
};
use gpui_component::IndexPath;
use gpui_component::list::{List, ListEvent, ListState};

use crate::runtime_data::RuntimeProjectData;
use crate::theme::{ActiveHullTheme as _, SURFACE_RADIUS, effective_appearance};

/// Room for the wrapped incomplete-discovery notice above the palette legend.
const PALETTE_NOTICE_RESERVE_HEIGHT: f32 = 64.0;

pub(crate) enum PaletteEvent {
    /// Escape, or a click outside the panel.
    Dismissed,
    Execute {
        id: PaletteResultId,
        keyboard_navigation: bool,
        query: String,
    },
}

pub(crate) struct CommandPalette {
    list: Entity<ListState<PaletteResults>>,
    open: bool,
    notice: Option<String>,
    diagnostics_expanded: bool,
    runtime_data: Option<RuntimeProjectData>,
    discovery: Task<()>,
    _list_subscription: Subscription,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

pub(crate) fn prompt_command_arguments(query: &str, name: &str) -> String {
    query
        .trim()
        .strip_prefix('/')
        .and_then(|query| query.strip_prefix(name))
        .filter(|suffix| suffix.is_empty() || suffix.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or_default()
        .to_owned()
}

impl CommandPalette {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let palette = cx.weak_entity();
        let list =
            cx.new(|cx| ListState::new(PaletteResults::new(palette), window, cx).searchable(true));
        let _list_subscription = cx.subscribe_in(&list, window, Self::on_list_event);
        Self {
            list,
            open: false,
            notice: None,
            diagnostics_expanded: false,
            runtime_data: None,
            discovery: Task::ready(()),
            _list_subscription,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn open(
        &mut self,
        items: Vec<PaletteResult>,
        running_seats: &[hull_core::SeatId],
        runtime_data: Option<RuntimeProjectData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open = true;
        self.notice = None;
        self.diagnostics_expanded = false;
        self.runtime_data = runtime_data;
        self.list.update(cx, |list, cx| {
            list.delegate_mut().set_items(items, running_seats);
            list.set_query("", window, cx);
            let first = list.delegate().first_available_path();
            list.set_selected_index(first, window, cx);
            list.scroll_to_item(IndexPath::default(), ScrollStrategy::Top, window, cx);
            list.focus(window, cx);
        });
        self.refresh_commands(window, cx);
        cx.notify();
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.discovery = Task::ready(());
        cx.notify();
    }

    pub(crate) fn set_notice(&mut self, notice: String, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        cx.notify();
    }

    fn hover(&mut self, path: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.list.update(cx, |list, cx| {
            let changed = list.selected_index() != Some(path);
            if changed {
                list.set_selected_index(Some(path), window, cx);
                cx.notify();
            }
            changed
        });
        if changed {
            self.notice = None;
            self.diagnostics_expanded = false;
        }
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        self.refresh_commands(window, cx);
    }

    fn on_list_event(
        &mut self,
        _: &Entity<ListState<PaletteResults>>,
        event: &ListEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ListEvent::Select(_) => {
                self.notice = None;
                self.diagnostics_expanded = false;
            }
            ListEvent::Confirm(path) => self.activate(*path, window, cx),
            // Escape first folds the skipped-definition details, then closes.
            ListEvent::Cancel if self.diagnostics_expanded => {
                self.diagnostics_expanded = false;
                self.list.update(cx, |list, cx| {
                    let path = list
                        .delegate()
                        .path_of(&PaletteResultId::PromptCommandDiagnostics);
                    list.set_selected_index(path, window, cx);
                });
            }
            ListEvent::Cancel => cx.emit(PaletteEvent::Dismissed),
        }
        cx.notify();
    }

    fn activate(&mut self, path: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        let (result, query) = {
            let delegate = self.list.read(cx).delegate();
            (delegate.result_at(path).cloned(), delegate.query.clone())
        };
        let Some(result) = result else {
            return;
        };
        if result.id == PaletteResultId::PromptCommandDiagnostics {
            self.diagnostics_expanded = !self.diagnostics_expanded;
        } else if let Availability::Unavailable(reason) = result.availability {
            self.notice = Some(reason);
        } else {
            match result.id {
                PaletteResultId::PromptCommandRetry => self.retry(window, cx),
                PaletteResultId::PromptCommandEmpty => {}
                id => {
                    if let PaletteResultId::Seat(seat_id) = &id {
                        self.list
                            .update(cx, |list, _| list.delegate_mut().remember_seat(seat_id));
                    }
                    cx.emit(PaletteEvent::Execute {
                        id,
                        keyboard_navigation: window.last_input_was_keyboard(),
                        query,
                    });
                }
            }
        }
    }

    /// Adds the project's prompt commands to the open palette. Dropping the task cancels a
    /// discovery that a newer open, retry or close has replaced.
    fn refresh_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.discovery = cx.spawn_in(window, async move |this, cx| {
            let registry = data.discover_commands().await;
            // The view or window may already be closed.
            this.update_in(cx, |palette, window, cx| {
                let mut discovered = Vec::new();
                match registry {
                    Ok(registry) => {
                        palette.notice = registry.incomplete_discovery_warning();
                        append_prompt_commands(&mut discovered, registry.entries());
                        append_prompt_command_diagnostics(&mut discovered, registry.diagnostics());
                    }
                    Err(error) => {
                        palette.notice = None;
                        append_prompt_command_retry(&mut discovered, &error);
                    }
                }
                palette.diagnostics_expanded = false;
                palette.list.update(cx, |list, cx| {
                    let selected = list
                        .selected_index()
                        .and_then(|path| list.delegate().result_at(path))
                        .map(|result| result.id.clone());
                    list.delegate_mut().replace_discovered(discovered);
                    let path = selected
                        .and_then(|id| list.delegate().path_of(&id))
                        .or_else(|| list.delegate().first_available_path());
                    list.set_selected_index(path, window, cx);
                    cx.notify();
                });
                cx.notify();
            })
            .ok();
        });
    }
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let (window_width, window_height) = (
            window.bounds().size.width / px(1.0),
            window.bounds().size.height / px(1.0),
        );
        let width = 560.0_f32.min((window_width - 32.0).max(0.0));
        let top = window_height * 0.18;
        let max_height = 420.0_f32.min((window_height - top - 16.0).max(0.0));
        // The diagnostic gets its own wrapping row, so reserve enough of the palette's height for
        // it while leaving results scrollable in short windows.
        let notice_height = if self.notice.is_some() {
            PALETTE_NOTICE_RESERVE_HEIGHT
        } else {
            0.0
        };
        let list = self.list.read(cx);
        let delegate = list.delegate();
        let has_results = delegate.result_at(IndexPath::new(0)).is_some();
        let compact = delegate.query.trim().is_empty() && has_results;
        let no_results = !delegate.query.trim().is_empty() && !has_results;
        let selected = list
            .selected_index()
            .and_then(|path| delegate.result_at(path));
        // ponytail: List needs equal row heights, so wrapping diagnostic details and the seat
        // overflow line sit under the list instead of between its rows.
        let mut panel = div()
            .absolute()
            .top(px(top))
            .left(px((window_width - width) / 2.0))
            .w(px(width))
            .max_h(px(max_height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .child(
                List::new(&self.list)
                    .search_placeholder("Search seats and actions")
                    .scrollbar_visible(false)
                    .when(compact, |list| {
                        list.pt(px(crate::theme::spacing::LG + crate::theme::spacing::XXXS))
                    })
                    .text_color(theme.text)
                    .max_h(px((max_height - notice_height - 112.0).max(0.0))),
            )
            .children(rows::diagnostic_details(
                selected,
                self.diagnostics_expanded,
                cx,
            ))
            .children(
                delegate
                    .seat_overflow_message()
                    .map(|message| rows::overflow_line(&message, cx)),
            )
            .children(
                self.notice
                    .as_deref()
                    .map(|notice| rows::notice(notice, cx)),
            )
            .child(rows::footer(compact, no_results, cx));
        if matches!(
            effective_appearance(window.appearance(), cx),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ) {
            panel = panel.shadow_lg();
        }
        div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(PaletteEvent::Dismissed);
                    cx.stop_propagation();
                }),
            )
            .child(panel.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
    }
}

#[cfg(test)]
mod tests {
    use super::prompt_command_arguments;

    #[test]
    fn prompt_command_keeps_arguments_typed_after_palette_selection() {
        assert_eq!(
            prompt_command_arguments("/review-diff src/main.rs --base main", "review-diff"),
            "src/main.rs --base main"
        );
        assert_eq!(
            prompt_command_arguments("/review-diffish", "review-diff"),
            ""
        );
    }
}
