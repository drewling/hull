mod commands;
mod results;
mod rows;
mod state;

pub(crate) use commands::prompt_command_arguments;
pub use results::{PaletteCommandId, PaletteResult, PaletteResultId, app_palette_results};
pub(crate) use results::{apply_keymap_shortcuts, label_match_ranges};
use rows::PaletteResults;
use state::{PaletteEffect, PaletteKey, PaletteState};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, Styled, Subscription, Task, Window,
    WindowAppearance, div, px,
};
use gpui_component::list::{List, ListEvent, ListState};

use crate::runtime_data::RuntimeProjectData;
use crate::theme::{
    ActiveHullTheme as _, PALETTE_NOTICE_RESERVE_HEIGHT, SURFACE_RADIUS, effective_appearance,
};

pub(crate) enum PaletteEvent {
    /// Escape, or a click outside the panel.
    Dismissed,
    Execute {
        id: PaletteResultId,
        keyboard_navigation: bool,
        query: String,
    },
}

pub(crate) struct PaletteOpening {
    pub items: Vec<PaletteResult>,
    pub running_seats: Vec<String>,
    pub runtime_data: Option<RuntimeProjectData>,
    pub return_focus: FocusHandle,
}

pub(crate) struct CommandPalette {
    list: Entity<ListState<PaletteResults>>,
    notice: Option<String>,
    base_items: Vec<PaletteResult>,
    runtime_data: Option<RuntimeProjectData>,
    return_focus: Option<FocusHandle>,
    enter_latched: bool,
    discovery: Task<()>,
    _list_subscription: Subscription,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl CommandPalette {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let palette = cx.weak_entity();
        let list = cx.new(|cx| {
            ListState::new(
                PaletteResults::new(PaletteState::new(Vec::new()), palette),
                window,
                cx,
            )
        });
        let _list_subscription = cx.subscribe_in(&list, window, Self::on_list_event);
        Self {
            list,
            notice: None,
            base_items: Vec::new(),
            runtime_data: None,
            return_focus: None,
            enter_latched: false,
            discovery: Task::ready(()),
            _list_subscription,
        }
    }

    pub(crate) fn is_open(&self, cx: &App) -> bool {
        self.list.read(cx).delegate().state.is_open()
    }

    pub(crate) fn open(
        &mut self,
        opening: PaletteOpening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        self.base_items = opening.items.clone();
        self.runtime_data = opening.runtime_data;
        self.return_focus = Some(opening.return_focus);
        self.edit(window, cx, |state| {
            state.replace_items(opening.items);
            state.prioritize_running_seats(&opening.running_seats);
            state.open();
        });
        self.refresh_commands(window, cx);
    }

    /// Closes the palette and hands back where focus should return.
    pub(crate) fn close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<FocusHandle> {
        self.discovery = Task::ready(());
        self.notice = None;
        self.edit(window, cx, PaletteState::close);
        self.return_focus.take()
    }

    pub(crate) fn set_notice(&mut self, notice: String, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        cx.notify();
    }

    /// Lets the shell swallow the key-repeat and key-up of the Enter that ran a command, so it
    /// cannot press the next focused control.
    pub(crate) fn swallow_enter_repeat(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &App,
    ) -> bool {
        if !event.keystroke.key.eq_ignore_ascii_case("enter") {
            return false;
        }
        let open = self.is_open(cx);
        let swallow = if event.is_held {
            self.enter_latched
        } else {
            self.enter_latched = open;
            false
        };
        if open || swallow {
            window.prevent_default();
        }
        swallow
    }

    pub(crate) fn consume_enter_key_up(&mut self, event: &gpui::KeyUpEvent) -> bool {
        let consume = event.keystroke.key.eq_ignore_ascii_case("enter") && self.enter_latched;
        if consume {
            self.enter_latched = false;
        }
        consume
    }

    pub(crate) fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.control && key.eq_ignore_ascii_case("p") {
            self.move_selection(PaletteKey::Up, window, cx);
        } else if modifiers.control && key.eq_ignore_ascii_case("n") {
            self.move_selection(PaletteKey::Down, window, cx);
        } else if !modifiers.control
            && !modifiers.platform
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.chars().any(char::is_control)
        {
            self.edit_query(window, cx, |state| state.insert_text(character));
        } else {
            self.handle_named_key(&key.to_ascii_lowercase(), event.is_held, window, cx);
        }
    }

    fn handle_named_key(
        &mut self,
        key: &str,
        is_held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            "up" => self.move_selection(PaletteKey::Up, window, cx),
            "down" => self.move_selection(PaletteKey::Down, window, cx),
            "pageup" => self.move_selection(PaletteKey::PageUp, window, cx),
            "pagedown" => self.move_selection(PaletteKey::PageDown, window, cx),
            "left" => self.edit(window, cx, |state| {
                if !state.collapse_diagnostics() {
                    state.move_cursor(-1);
                }
            }),
            "right" => self.edit(window, cx, |state| state.move_cursor(1)),
            "home" => self.edit(window, cx, PaletteState::move_cursor_to_start),
            "end" => self.edit(window, cx, PaletteState::move_cursor_to_end),
            "backspace" => self.edit_query(window, cx, PaletteState::backspace),
            "delete" => self.edit_query(window, cx, PaletteState::delete_forward),
            "enter" if !is_held => self.activate(true, window, cx),
            "escape" => self.dismiss_if_closed(window, cx),
            _ => {}
        }
    }

    fn dismiss_if_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit(window, cx, |state| state.handle_key(PaletteKey::Escape))
            == Some(PaletteEffect::Close)
        {
            cx.emit(PaletteEvent::Dismissed);
        }
    }

    fn move_selection(&mut self, key: PaletteKey, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        self.edit(window, cx, |state| state.handle_key(key));
    }

    fn edit_query(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut PaletteState),
    ) {
        self.notice = None;
        self.edit(window, cx, change);
    }

    fn hover(&mut self, id: &PaletteResultId, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit(window, cx, |state| {
            state.selected_id() != Some(id) && state.select_result(id)
        }) {
            self.notice = None;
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
        // The Retry row is activated by its own button, not by clicking the row.
        if matches!(event, ListEvent::Confirm(_))
            && self.list.read(cx).delegate().state.selected_id()
                != Some(&PaletteResultId::PromptCommandRetry)
        {
            self.notice = None;
            self.activate(false, window, cx);
        }
    }

    fn activate(&mut self, keyboard_navigation: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (effect, query) = self.edit(window, cx, |state| {
            (
                state.handle_key(PaletteKey::Enter),
                state.query().to_owned(),
            )
        });
        match effect {
            Some(PaletteEffect::Unavailable(reason)) => self.notice = Some(reason),
            Some(PaletteEffect::Execute(PaletteResultId::PromptCommandRetry)) => {
                self.retry(window, cx);
            }
            Some(PaletteEffect::Execute(
                PaletteResultId::PromptCommandEmpty | PaletteResultId::PromptCommandDiagnostics,
            )) => {}
            Some(PaletteEffect::Execute(id)) => {
                if let PaletteResultId::Seat(seat_id) = &id {
                    self.edit(window, cx, |state| state.remember_seat(seat_id));
                }
                cx.emit(PaletteEvent::Execute {
                    id,
                    keyboard_navigation,
                    query,
                });
            }
            Some(
                PaletteEffect::Close
                | PaletteEffect::DiagnosticsToggled
                | PaletteEffect::CollapseDiagnostics,
            )
            | None => {}
        }
        cx.notify();
    }

    /// Applies a state change, then mirrors the selection into the list and scrolls to it.
    fn edit<R>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut PaletteState) -> R,
    ) -> R {
        let out = self.list.update(cx, |list, cx| {
            let out = change(&mut list.delegate_mut().state);
            let selected = list.delegate().selected_path();
            list.set_selected_index(selected, window, cx);
            list.scroll_to_selected_item(window, cx);
            cx.notify();
            out
        });
        cx.notify();
        out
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
        let state = &self.list.read(cx).delegate().state;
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
            .child(rows::search_header(state, cx))
            .child(
                List::new(&self.list)
                    .scrollbar_visible(false)
                    .max_h(px((max_height - notice_height - 112.0).max(0.0))),
            )
            .children(rows::diagnostic_details(state, cx))
            .children(
                state
                    .seat_overflow_message()
                    .map(|message| rows::overflow_line(&message, cx)),
            )
            .children(
                self.notice
                    .as_deref()
                    .map(|notice| rows::notice(notice, cx)),
            )
            .child(rows::footer(state, cx));
        if matches!(
            effective_appearance(window.appearance()),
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
