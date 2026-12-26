use super::helpers::{WideFocusTarget, focus_narrow_detail, set_keyboard_navigation_active};
use super::stop_team::StopTeamState;
use super::{AppDestination, AppShell, selected_seat_unavailability};
use crate::keymap::{self, ActionId, KeymapState};
use crate::palette::Availability;
use crate::palette::{
    CommandPalette, PaletteCommandId, PaletteEvent, PaletteResult, PaletteResultId,
    app_palette_results, apply_keymap_shortcuts, project_palette_results, prompt_command_arguments,
};
use crate::toast_stack::ToastWindowExt as _;
use crate::view_model::AppSeatStatus;
use crate::view_model::app_seat_status_for_view;
use gpui::{App, AppContext as _, Context, Entity, Window};

struct PaletteDraftNotice;

impl AppShell {
    pub(super) fn palette_is_open(&self, cx: &App) -> bool {
        self.palette
            .as_ref()
            .is_some_and(|palette| palette.read(cx).is_open())
    }

    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_is_open(cx) {
            self.close_palette(window, cx);
        } else {
            self.open_palette(window, cx);
        }
        cx.notify();
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_toast::<PaletteDraftNotice>(cx);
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
        let mut items = app_palette_results(&self.snapshot, selected_id);
        items.extend(project_palette_results(self.sidebar.read(cx).projects()));
        if let Some(keymap) = cx.try_global::<KeymapState>() {
            apply_keymap_shortcuts(&mut items, keymap);
        }
        self.apply_palette_availability(&mut items, cx);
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

    /// Marks the actions whose controls need state the palette cannot see: an open chat, an open
    /// seat, or a team that is running and not already stopping. Execution checks the same state.
    fn apply_palette_availability(&self, items: &mut [PaletteResult], cx: &gpui::App) {
        let has_chat = self.active_conversation_view(cx).is_some();
        let has_seat = self.active_seat_view(cx).is_some();
        let stop_team = self.stop_team_state();
        for item in items {
            if item.availability != Availability::Available {
                continue;
            }
            let PaletteResultId::Command(command) = &item.id else {
                continue;
            };
            let reason = match command {
                PaletteCommandId::FindInChat | PaletteCommandId::Dictate if !has_chat => {
                    "Open a chat first"
                }
                // Without a chat it opens the project lead's.
                PaletteCommandId::BrowseProjectFiles
                    if !has_chat && self.runtime_data.is_none() =>
                {
                    "Open a project first"
                }
                PaletteCommandId::OpenTerminal if !has_seat => "Open a seat first",
                PaletteCommandId::StopTeam => match stop_team {
                    StopTeamState::Ready(_) => continue,
                    StopTeamState::Stopping(_) => "Stopping the team",
                    StopTeamState::Hidden => "Nothing is running in this project",
                },
                _ => continue,
            };
            item.availability = Availability::Unavailable(reason.to_owned());
        }
    }

    /// Closes the palette and puts focus back where it was, or on the open composer.
    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = &self.palette {
            palette.update(cx, CommandPalette::close);
        }
        if let Some(focus_handle) = self.palette_return_focus.take() {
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
        } else if matches(ActionId::OpenHull) {
            if !event.is_held {
                self.close_palette(window, cx);
                self.open_hull_conversation(window, cx);
                window.prevent_default();
            }
        } else if switch_project {
            if !event.is_held {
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
            return self.open_indexed_destination(event, window, cx);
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
            PaletteEvent::ReturnDraft(draft) => {
                if self
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| draft.belongs_to(data))
                    && let Some(palette) = &self.palette
                {
                    palette.update(cx, |palette, cx| {
                        palette.return_command_draft(draft.clone(), window, cx)
                    });
                }
            }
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

    pub(super) fn execute_palette_result(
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
            PaletteResultId::Project(project) => {
                let name = self
                    .sidebar
                    .read(cx)
                    .projects()
                    .iter()
                    .find(|candidate| candidate.id == project && candidate.archived_at.is_none())
                    .map(|candidate| candidate.name.clone());
                if let Some(name) = name {
                    self.close_palette(window, cx);
                    self.ui.roster.sidebar_overlay = false;
                    self.switch_project(project, name, false, cx);
                    self.focus_handle.focus(window, cx);
                }
            }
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
            PaletteResultId::Command(PaletteCommandId::OpenSettings) => {
                self.close_palette(window, cx);
                self.open_settings(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenSettingsPage(page)) => {
                self.close_palette(window, cx);
                self.open_settings(window, cx);
                if let Some(settings) = self.settings_view.clone() {
                    settings.update(cx, |settings, cx| {
                        settings.select_page(page, cx);
                        settings.focus_page_entry(window, cx);
                    });
                }
            }
            PaletteResultId::Command(PaletteCommandId::SetAppearance(choice)) => {
                self.close_palette(window, cx);
                self.ensure_settings_view(window, cx);
                if let Some(settings) = self.settings_view.clone() {
                    settings.update(cx, |settings, cx| {
                        settings.choose_appearance(choice.window_appearance(), window, cx);
                    });
                }
            }
            PaletteResultId::Command(
                command @ (PaletteCommandId::CheckForUpdates | PaletteCommandId::InstallCli),
            ) => {
                self.close_palette(window, cx);
                // Both run in the About window, where the result stays visible.
                if command == PaletteCommandId::CheckForUpdates {
                    window.dispatch_action(Box::new(crate::CheckForUpdates), cx);
                } else {
                    window.dispatch_action(Box::new(crate::InstallCli), cx);
                }
            }
            PaletteResultId::Command(PaletteCommandId::AddMcpServer) => {
                self.close_palette(window, cx);
                self.open_settings(window, cx);
                if let Some(settings) = self.settings_view.clone() {
                    settings.update(cx, |settings, cx| {
                        settings.select_page(crate::settings_view::SettingsPage::Mcp, cx);
                        settings.add_mcp_server(window, cx);
                    });
                }
            }
            PaletteResultId::Command(PaletteCommandId::OpenAwayBriefing) => {
                self.close_palette(window, cx);
                self.open_away_briefing(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ToggleAway) => {
                self.close_palette(window, cx);
                self.away.update(cx, |away, cx| {
                    let is_away = away.is_away();
                    away.request_mode(!is_away, cx);
                });
            }
            PaletteResultId::Command(
                command @ (PaletteCommandId::FindInChat
                | PaletteCommandId::StopWork
                | PaletteCommandId::BrowseProjectFiles
                | PaletteCommandId::Dictate),
            ) => {
                let Some(view) = self.active_conversation_view(cx).cloned() else {
                    if command == PaletteCommandId::BrowseProjectFiles
                        && self.runtime_data.is_some()
                    {
                        self.close_palette(window, cx);
                        self.pending_lead_files = true;
                        self.open_lead_chat(window, cx);
                        return;
                    }
                    if let Some(palette) = &self.palette {
                        palette.update(cx, |palette, cx| {
                            palette.set_notice("Open a chat first".to_owned(), cx);
                        });
                    }
                    return;
                };
                if command == PaletteCommandId::StopWork
                    && !view.update(cx, |view, cx| view.stop_active_run(cx))
                {
                    if let Some(palette) = &self.palette {
                        palette.update(cx, |palette, cx| {
                            palette.set_notice("Nothing is running in this chat".to_owned(), cx);
                        });
                    }
                    return;
                }
                self.close_palette(window, cx);
                view.update(cx, |view, cx| match command {
                    PaletteCommandId::FindInChat => view.open_find(window, cx),
                    PaletteCommandId::BrowseProjectFiles => {
                        view.file_preview.clone().update(cx, |preview, cx| {
                            preview.open_project_files(window, cx);
                        });
                    }
                    PaletteCommandId::Dictate => view.toggle_dictation(window, cx),
                    _ => {}
                });
            }
            PaletteResultId::Command(PaletteCommandId::OpenTerminal) => {
                let Some(view) = self.active_seat_view(cx).cloned() else {
                    if let Some(palette) = &self.palette {
                        palette.update(cx, |palette, cx| {
                            palette.set_notice("Open a seat first".to_owned(), cx);
                        });
                    }
                    return;
                };
                self.close_palette(window, cx);
                view.update(cx, |view, cx| view.open_terminal(window, cx));
            }
            PaletteResultId::Command(PaletteCommandId::ToggleTeamChats) => {
                self.close_palette(window, cx);
                self.toggle_team_chats(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::NewWork) => {
                self.close_palette(window, cx);
                self.open_lead_chat(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::StopTeam) => {
                // State may have changed since the palette opened.
                if !matches!(self.stop_team_state(), StopTeamState::Ready(_)) {
                    if let Some(palette) = &self.palette {
                        palette.update(cx, |palette, cx| {
                            palette.set_notice("Nothing is running in this project".to_owned(), cx);
                        });
                    }
                    return;
                }
                self.close_palette(window, cx);
                self.stop_team(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou) => {
                self.select_next_seat_needing_you(keyboard_navigation, window, cx);
                self.close_palette(window, cx);
            }
        }
    }

    pub(super) fn show_palette_draft_notice(&self, window: &Window, cx: &mut Context<Self>) {
        if !self.palette_is_open(cx) {
            window.push_toast(
                crate::toast_stack::Notice::error()
                    .id::<PaletteDraftNotice>()
                    .message("Command not added. Draft kept.")
                    .with_dismiss("palette-draft-notice-dismiss"),
                cx,
            );
        }
    }

    pub(super) fn retain_pending_palette_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.pending_palette_draft.take() else {
            return;
        };
        if let Some(palette) = &self.palette {
            palette.update(cx, |palette, cx| palette.retain_command_draft(draft, cx));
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
        self.retain_pending_palette_draft(cx);
        self.pending_palette_draft = self
            .runtime_data
            .as_ref()
            .map(|data| std::rc::Rc::new(crate::palette::PaletteDraft::new(data, query)));
        self.close_palette(window, cx);
        self.pending_lead_command = Some(if arguments.is_empty() {
            format!("/{name}")
        } else {
            format!("/{name} {arguments}")
        });
        self.open_lead_chat(window, cx);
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
        self.ui.roster.sidebar_overlay = false;
        self.rail_index = index;
        self.set_destination(AppDestination::Seats, cx);
        self.sync_seat_view(window, cx);
        if keyboard_navigation {
            focus_narrow_detail(&mut self.ui.roster);
        } else {
            set_keyboard_navigation_active(&mut self.ui.roster, false);
        }
        cx.notify();
        let starting_focus = window.focused(cx);
        let seat_view_id = self.active_seat_view(cx).map(Entity::entity_id);
        cx.on_next_frame(window, move |shell, window, cx| {
            if window.focused(cx) == starting_focus
                && let Some(view) = shell.active_seat_view(cx)
                && Some(view.entity_id()) == seat_view_id
            {
                view.update(cx, |view, cx| view.focus_composer(window, cx));
            }
        });
    }
}
