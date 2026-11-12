use super::helpers::{
    WideFocusTarget, focus_narrow_detail, schedule_composer_on_next_frame,
    set_keyboard_navigation_active,
};
use super::{AppDestination, AppShell, selected_seat_unavailability};
use crate::keymap::{self, ActionId, KeymapState};
use crate::palette::{
    CommandPalette, PaletteCommandId, PaletteEvent, PaletteResultId, app_palette_results,
    apply_keymap_shortcuts, prompt_command_arguments,
};
use crate::view_model::AppSeatStatus;
use crate::view_model::app_seat_status_for_view;
use gpui::{App, AppContext as _, Context, Entity, Window};

impl AppShell {
    pub(super) fn palette_is_open(&self, cx: &App) -> bool {
        self.palette
            .as_ref()
            .is_some_and(|palette| palette.read(cx).is_open())
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_return_focus = Some(window.focused(cx).unwrap_or_else(|| {
            if self.ui.roster.sidebar_overlay {
                self.overlay_focus_handle.clone()
            } else {
                self.focus_handle.clone()
            }
        }));
        let selected_id = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.seat);
        let start_work_reason = self
            .new_work
            .as_ref()
            .map_or(Some("Open New work first"), |composer| {
                composer.read(cx).palette_start_reason()
            });
        let mut items = app_palette_results(&self.snapshot, selected_id, start_work_reason);
        let expanded = if window.bounds().size.width < gpui::px(960.) {
            self.ui.roster.sidebar_overlay
        } else {
            self.ui.roster.wide_sidebar_visibility == super::WideSidebarVisibility::Visible
        };
        if let Some(item) = items
            .iter_mut()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::ToggleSidebar))
        {
            item.label = if expanded {
                "Hide sidebar"
            } else {
                "Show sidebar"
            }
            .to_owned();
        }
        if let Some(keymap) = cx.try_global::<KeymapState>() {
            apply_keymap_shortcuts(&mut items, keymap);
        }
        let running_seats: Vec<hull_core::SeatId> = self
            .snapshot
            .seats
            .iter()
            .filter(|seat| app_seat_status_for_view(seat) == AppSeatStatus::Running)
            .map(|seat| seat.seat)
            .collect();
        let palette = self.palette.clone().unwrap_or_else(|| {
            let palette = cx.new(|cx| CommandPalette::new(window, cx));
            cx.subscribe_in(&palette, window, Self::on_palette_event)
                .detach();
            self.palette = Some(palette.clone());
            palette
        });
        let runtime_data = self.runtime_data.clone();
        palette.update(cx, |palette, cx| {
            palette.open(items, &running_seats, runtime_data, window, cx);
        });
        cx.notify();
    }

    /// Closes the palette and puts focus back where it was, or on the open composer.
    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = &self.palette {
            palette.update(cx, CommandPalette::close);
        }
        if let Some(composer) = &self.new_work
            && composer.read(cx).is_open()
        {
            composer.update(cx, |composer, cx| composer.focus_editor(window, cx));
        } else if let Some(focus_handle) = self.palette_return_focus.take() {
            focus_handle.focus(window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    /// The shortcuts that still work while the palette's search input has focus.
    pub(super) fn handle_palette_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let matches = |action| {
            cx.try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, action, state))
        };
        let toggle_palette = matches(ActionId::OpenCommandPalette);
        let switch_project = matches(ActionId::SwitchProject);
        let toggle_sidebar = matches(ActionId::ToggleSidebar);
        if toggle_palette {
            self.close_palette(window, cx);
        } else if switch_project {
            if !event.is_held
                && self
                    .new_work
                    .as_ref()
                    .is_none_or(|composer| !composer.read(cx).is_open())
            {
                self.close_palette(window, cx);
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.set_switcher_open(true, cx));
                window.prevent_default();
            }
        } else if toggle_sidebar {
            if !event.is_held {
                self.toggle_sidebar_overlay(window, cx);
            }
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn on_palette_event(
        &mut self,
        palette: &Entity<CommandPalette>,
        event: &PaletteEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaletteEvent::Dismissed => self.close_palette(window, cx),
            PaletteEvent::Execute {
                id,
                keyboard_navigation,
                query,
            } => {
                if let PaletteResultId::Seat(seat_id) = id
                    && let Some(reason) = selected_seat_unavailability(&self.snapshot, *seat_id)
                {
                    palette.update(cx, |palette, cx| palette.set_notice(reason.to_owned(), cx));
                    return;
                }
                self.ui.palette_enter_key_up_pending = *keyboard_navigation;
                self.execute_palette_result(id.clone(), query, *keyboard_navigation, window, cx);
            }
        }
    }

    fn execute_palette_result(
        &mut self,
        id: PaletteResultId,
        query: &str,
        keyboard_navigation: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match id {
            PaletteResultId::PromptCommand(name) => {
                self.execute_prompt_command(&name, query, window, cx);
            }
            // The palette handles these itself.
            PaletteResultId::PromptCommandRetry
            | PaletteResultId::PromptCommandEmpty
            | PaletteResultId::PromptCommandDiagnostics => {}
            PaletteResultId::Seat(seat_id) => {
                self.started_seat_to_select = None;
                self.selected_index = self
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.seat == seat_id);
                self.open_selected_seat_from_palette(keyboard_navigation, window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::FocusSeatList) => {
                self.close_palette(window, cx);
                if keyboard_navigation {
                    set_keyboard_navigation_active(&mut self.ui.roster, true);
                    self.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
                }
                self.focus_handle.focus(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ToggleSidebar) => {
                self.toggle_sidebar_overlay(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenProjectSwitcher) => {
                self.close_palette(window, cx);
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.set_switcher_open(true, cx));
            }
            PaletteResultId::Command(PaletteCommandId::OpenProject) => {
                self.close_palette(window, cx);
                self.create_project_from_picker(cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat) => {
                self.open_selected_seat_from_palette(keyboard_navigation, window, cx);
            }
            PaletteResultId::Command(
                command @ (PaletteCommandId::OpenHull
                | PaletteCommandId::OpenInbox
                | PaletteCommandId::OpenRoutines
                | PaletteCommandId::OpenUserModel),
            ) => {
                self.close_palette(window, cx);
                match command {
                    PaletteCommandId::OpenHull => self.open_hull_conversation(window, cx),
                    PaletteCommandId::OpenInbox => {
                        self.enter_inbox(window, cx);
                        if let Some(inbox) = &self.inbox {
                            inbox.update(cx, |inbox, cx| inbox.focus(window, cx));
                        }
                    }
                    PaletteCommandId::OpenRoutines => self.open_routines(window, cx),
                    PaletteCommandId::OpenUserModel => self.open_user_model(window, cx),
                    _ => {}
                }
            }
            PaletteResultId::Command(
                PaletteCommandId::OpenSettings | PaletteCommandId::OpenShortcuts,
            ) => {
                self.close_palette(window, cx);
                self.open_settings_from_interaction(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::NewWork) => {
                self.close_palette(window, cx);
                self.open_new_work(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ScheduleWork) => {
                self.close_palette(window, cx);
                if let Some(composer) = self.new_work.clone() {
                    schedule_composer_on_next_frame(composer, window);
                }
            }
            PaletteResultId::Command(PaletteCommandId::StartWork) => {
                self.close_palette(window, cx);
                if let Some(composer) = &self.new_work {
                    composer.update(
                        cx,
                        crate::runtime_data::new_work::NewWorkComposer::start_from_palette,
                    );
                }
            }
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou) => {
                self.select_next_seat_needing_you(keyboard_navigation, window, cx);
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(_) => {
                if let Some(palette) = &self.palette {
                    palette.update(cx, |palette, cx| {
                        palette.set_notice("This action is not available yet.".to_owned(), cx);
                    });
                }
            }
        }
    }

    fn execute_prompt_command(
        &mut self,
        name: &str,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let arguments = prompt_command_arguments(query, name);
        self.close_palette(window, cx);
        self.initialize_new_work(window, cx);
        if let (Some(data), Some(composer)) = (&self.runtime_data, &self.new_work) {
            let project = data.project();
            let project_name = data.project_name().to_owned();
            composer.update(cx, |composer, cx| {
                composer.open_for_prompt_command(
                    project,
                    project_name,
                    name,
                    &arguments,
                    window,
                    cx,
                );
            });
        } else {
            self.new_work_notice = Some("Connect Hull before using project commands".to_owned());
            cx.notify();
        }
    }

    fn open_selected_seat_from_palette(
        &mut self,
        keyboard_navigation: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        let Some(index) = self
            .selected_index
            .filter(|index| *index < self.snapshot.seats.len())
        else {
            return;
        };
        self.rail_index = index;
        self.set_destination(AppDestination::Seats, cx);
        self.sync_seat_view(window, cx);
        if keyboard_navigation {
            focus_narrow_detail(&mut self.ui.roster);
        } else {
            set_keyboard_navigation_active(&mut self.ui.roster, false);
        }
        cx.notify();
        cx.on_next_frame(window, |shell, window, cx| {
            if let Some(view) = shell.seat_view.as_ref() {
                view.update(cx, |view, cx| view.focus_composer(window, cx));
            }
        });
    }
}
