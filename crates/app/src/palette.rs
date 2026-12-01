mod results;
mod rows;

pub(crate) use results::apply_keymap_shortcuts;
use results::{
    Availability, append_prompt_command_diagnostics, append_prompt_command_retry,
    append_prompt_commands,
};
pub use results::{PaletteCommandId, PaletteResult, PaletteResultId, app_palette_results};
use rows::PaletteResults;

use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, ScrollStrategy, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::list::{List, ListEvent, ListState};
use gpui_component::{Disableable as _, IndexPath, Sizable};
use gpui_kit::TestSupportExt as _;
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};
use std::rc::Rc;

use crate::runtime_data::RuntimeProjectData;
use crate::theme::ActiveHullTheme as _;

/// Room for the wrapped incomplete-discovery notice above the palette legend.
const PALETTE_NOTICE_RESERVE_HEIGHT: f32 = 64.0;

pub(crate) enum PaletteEvent {
    /// Escape, or a click outside the panel.
    Dismissed,
    ReturnDraft(Rc<PaletteDraft>),
    Execute {
        id: PaletteResultId,
        keyboard_navigation: bool,
        query: String,
    },
}

pub(crate) struct PaletteDraft {
    project: hull_core::ProjectId,
    host: crate::runtime_data::RuntimeHostData,
    command: String,
    query: String,
}

impl PaletteDraft {
    pub(crate) fn new(data: &RuntimeProjectData, command: &str, query: &str) -> Self {
        Self {
            project: data.project(),
            host: data.host_data(),
            command: command.to_owned(),
            query: query.to_owned(),
        }
    }

    pub(crate) fn belongs_to(&self, data: &RuntimeProjectData) -> bool {
        data.project() == self.project && data.host_data().same_host(&self.host)
    }
}

pub(crate) struct CommandPalette {
    list: Entity<ListState<PaletteResults>>,
    search: Entity<InputState>,
    open: bool,
    notice: Option<String>,
    diagnostics_expanded: bool,
    recoverable_drafts: Vec<Rc<PaletteDraft>>,
    runtime_data: Option<RuntimeProjectData>,
    discovery: Task<()>,
    _list_subscription: Subscription,
    _search_subscription: Subscription,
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
        let list = cx.new(|cx| ListState::new(PaletteResults::new(palette), window, cx));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search seats and actions"));
        let _list_subscription = cx.subscribe_in(&list, window, Self::on_list_event);
        let _search_subscription =
            cx.subscribe_in(&search, window, |palette, search, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = search.read(cx).value().to_string();
                    palette
                        .list
                        .update(cx, |list, cx| list.set_query(&query, window, cx));
                }
                cx.notify();
            });
        Self {
            list,
            search,
            open: false,
            notice: None,
            diagnostics_expanded: false,
            recoverable_drafts: Vec::new(),
            runtime_data: None,
            discovery: Task::ready(()),
            _list_subscription,
            _search_subscription,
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
        });
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus_handle(cx).focus(window, cx);
        });
        self.refresh_commands(window, cx);
        cx.notify();
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.discovery = Task::ready(());
        cx.notify();
    }

    pub(crate) fn retain_command_draft(&mut self, draft: Rc<PaletteDraft>, cx: &mut Context<Self>) {
        if !self
            .recoverable_drafts
            .iter()
            .any(|current| Rc::ptr_eq(current, &draft))
        {
            self.recoverable_drafts.push(draft);
            cx.notify();
        }
    }

    pub(crate) fn can_return_command_draft(
        &self,
        draft: &Rc<PaletteDraft>,
        cx: &gpui::App,
    ) -> bool {
        self.open
            && self
                .recoverable_drafts
                .iter()
                .any(|current| Rc::ptr_eq(current, draft))
            && self.search.read(cx).value().is_empty()
            && self
                .runtime_data
                .as_ref()
                .is_some_and(|data| draft.belongs_to(data))
            && self
                .list
                .read(cx)
                .delegate()
                .has_available_command(&draft.command)
    }

    pub(crate) fn return_command_draft(
        &mut self,
        draft: Rc<PaletteDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .recoverable_drafts
            .iter()
            .position(|current| Rc::ptr_eq(current, &draft))
        else {
            return;
        };
        if !self.can_return_command_draft(&draft, cx) {
            return;
        }
        self.recoverable_drafts.remove(index);
        self.list
            .update(cx, |list, cx| list.set_query(&draft.query, window, cx));
        self.search.update(cx, |search, cx| {
            search.set_value(draft.query.clone(), window, cx);
            search.focus_handle(cx).focus(window, cx);
        });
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

    fn forward_list_action(
        &self,
        action: &dyn gpui::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.list
            .focus_handle(cx)
            .dispatch_action(action, window, cx);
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
        let recovery = self.runtime_data.as_ref().and_then(|data| {
            self.recoverable_drafts
                .iter()
                .find(|draft| draft.belongs_to(data))
                .cloned()
        });
        let mut notice_height = if self.notice.is_some() {
            PALETTE_NOTICE_RESERVE_HEIGHT
        } else {
            0.0
        };
        if recovery.is_some() {
            notice_height += PALETTE_NOTICE_RESERVE_HEIGHT;
        }
        let list = self.list.read(cx);
        let delegate = list.delegate();
        let has_results = delegate.result_at(IndexPath::new(0)).is_some();
        let compact = delegate.query.trim().is_empty() && has_results;
        let no_results = !delegate.query.trim().is_empty() && !has_results;
        let selected = list
            .selected_index()
            .and_then(|path| delegate.result_at(path));
        let search_focused =
            self.search.focus_handle(cx).is_focused(window) && window.last_input_was_keyboard();
        let recovery_row = recovery.map(|draft| {
            let search_empty = self.search.read(cx).value().is_empty();
            let ready = self.can_return_command_draft(&draft, cx);
            let message = if !search_empty {
                "Command not inserted. Clear the search to return to your saved draft."
            } else {
                "Command not inserted. Return to your draft when its command is available."
            };
            let retry = crate::components::action_button(
                "palette-return-command-draft",
                crate::components::ActionVariant::Outline,
                crate::components::ActionSize::Small,
            )
            .label("Return to draft")
            .disabled(!ready)
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(PaletteEvent::ReturnDraft(draft.clone()));
            }));
            crate::components::error_state_with_button(
                "palette-command-draft".into(),
                message,
                retry,
                cx,
            )
            .id("palette-command-draft-status")
            .role(gpui::Role::Status)
            .aria_label(message)
            .test_support()
        });
        // ponytail: List needs equal row heights, so wrapping diagnostic details and the seat
        // overflow line sit under the list instead of between its rows.
        let panel = crate::components::raised_surface(theme)
            .absolute()
            .top(px(top))
            .left(px((window_width - width) / 2.0))
            .w(px(width))
            .max_h(px(max_height))
            .flex()
            .flex_col()
            .shadow(vec![crate::theme::menu_shadow()])
            .key_context("List")
            .on_action(cx.listener(|palette, action: &SelectUp, window, cx| {
                palette.forward_list_action(action, window, cx);
            }))
            .on_action(cx.listener(|palette, action: &SelectDown, window, cx| {
                palette.forward_list_action(action, window, cx);
            }))
            .on_action(cx.listener(|palette, action: &Confirm, window, cx| {
                palette.forward_list_action(action, window, cx);
            }))
            .on_action(cx.listener(|palette, _: &Cancel, window, cx| {
                let list = palette.list.clone();
                palette.on_list_event(&list, &ListEvent::Cancel, window, cx);
            }))
            .child(
                div()
                    .h(px(crate::theme::spacing::XL + crate::theme::spacing::XS))
                    .flex_shrink_0()
                    .pt(px(crate::theme::spacing::XS - crate::theme::spacing::XXXS))
                    .child(
                        crate::components::outlined_surface(div(), theme)
                            .relative()
                            .h(px(crate::theme::CONTROL_HEIGHT))
                            .rounded(px(crate::theme::CONTROL_RADIUS))
                            .child(
                                crate::components::search_input(Input::new(&self.search), cx)
                                    .aria_label("Search seats and actions")
                                    .small()
                                    .h_full()
                                    .px(px(crate::theme::spacing::XS + crate::theme::spacing::XXXS))
                                    .gap(
                                        px(crate::theme::spacing::XS + crate::theme::spacing::XXXS),
                                    )
                                    .text_size(px(crate::theme::BODY_SIZE))
                                    .appearance(false)
                                    .cleanable(false),
                            )
                            .when(search_focused, |row| {
                                row.child(crate::theme::focus_outline(
                                    crate::theme::SURFACE_RADIUS,
                                    -crate::theme::spacing::XXS,
                                    theme.focus,
                                ))
                            }),
                    ),
            )
            .child(
                List::new(&self.list)
                    .scrollbar_visible(false)
                    .when(compact, |list| {
                        list.pt(px(crate::theme::spacing::XS - crate::theme::spacing::XXXS))
                            .pb(px(crate::theme::spacing::SM))
                    })
                    .when(!compact && !no_results, |list| {
                        list.pt(px(crate::theme::spacing::XXS))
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
            .children(recovery_row)
            .child(rows::footer(compact, no_results, cx));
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
    use super::{CommandPalette, app_palette_results, prompt_command_arguments};
    use crate::view_model::{CaptureState, fixture_snapshot};
    use gpui::Focusable;

    #[gpui::test]
    fn palette_search_keeps_input_focus_and_keyboard_selection(cx: &mut gpui::TestAppContext) {
        cx.update(crate::theme::init_test_app);
        let items = app_palette_results(&fixture_snapshot(CaptureState::NoProject), None);
        let (palette, window) = cx.add_window_view(|window, cx| {
            let mut palette = CommandPalette::new(window, cx);
            palette.open(items, &[], None, window, cx);
            palette
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_input("settings");
        window.run_until_parked();
        window.update(|window, cx| window.draw(cx).clear(cx));
        let first = window.update(|_, cx| {
            let palette = palette.read(cx);
            assert_eq!(palette.search.read(cx).value(), "settings");
            palette.list.read(cx).selected_index().unwrap()
        });
        window.simulate_keystrokes("down");
        window.update(|window, cx| {
            let palette = palette.read(cx);
            assert_ne!(palette.list.read(cx).selected_index(), Some(first));
            assert!(palette.search.focus_handle(cx).is_focused(window));
        });
    }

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
