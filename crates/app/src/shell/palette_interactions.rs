#[allow(clippy::wildcard_imports)]
use super::*;

fn prompt_command_arguments(query: &str, name: &str) -> String {
    query
        .trim()
        .strip_prefix('/')
        .and_then(|query| query.strip_prefix(name))
        .filter(|suffix| suffix.is_empty() || suffix.starts_with(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or_default()
        .to_owned()
}

impl AppShell {
    pub(super) fn selected_control_action_state(
        &self,
        cx: &gpui::App,
    ) -> Option<crate::seat_view::ControlActionState> {
        let selected_id = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.id.as_str())?;
        let runtime_seat = self
            .runtime_seats
            .iter()
            .find(|seat| seat.seat.to_string() == selected_id)?;
        let view = self.seat_view.as_ref()?;
        view.read(cx)
            .control_action_state_for(runtime_seat.project, runtime_seat.seat)
    }

    pub(super) fn handle_seat_control_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.is_held
            || !cx
                .try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, ActionId::SeatControl, state))
            || !(self.palette.is_open()
                || (self.destination == AppDestination::Seats
                    && !self
                        .new_work
                        .as_ref()
                        .is_some_and(|composer| composer.read(cx).is_open())))
        {
            return false;
        }
        self.activate_selected_control_shortcut(window, cx);
        window.prevent_default();
        true
    }

    pub(super) fn activate_selected_control_shortcut(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.selected_control_action_state(cx) else {
            self.palette_notice = Some("Select an available seat to control".to_owned());
            cx.notify();
            return;
        };
        let command = match state.presentation {
            crate::seat_view::ControlPresentation::Observing
            | crate::seat_view::ControlPresentation::ControlReady
            | crate::seat_view::ControlPresentation::Blocked
                if state.can_take_control =>
            {
                PaletteCommandId::TakeControl
            }
            crate::seat_view::ControlPresentation::YouHaveControl
                if state.can_hand_back_control =>
            {
                PaletteCommandId::HandBackControl
            }
            crate::seat_view::ControlPresentation::Observing
            | crate::seat_view::ControlPresentation::ControlReady
            | crate::seat_view::ControlPresentation::Blocked
            | crate::seat_view::ControlPresentation::YouHaveControl => {
                self.palette_notice = Some("Seat control is not available right now".to_owned());
                cx.notify();
                return;
            }
            crate::seat_view::ControlPresentation::TakingControl
            | crate::seat_view::ControlPresentation::HandingBack => {
                self.palette_notice = Some("Seat control is already changing".to_owned());
                cx.notify();
                return;
            }
        };
        self.execute_seat_control_action(command, window, cx);
    }

    fn execute_seat_control_action(
        &mut self,
        command: PaletteCommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.selected_control_action_state(cx) else {
            self.palette_notice = Some("Select an available seat to control".to_owned());
            return;
        };
        let view = self.seat_view.clone();
        match (command, state.presentation) {
            (
                PaletteCommandId::TakeControl,
                crate::seat_view::ControlPresentation::Observing
                | crate::seat_view::ControlPresentation::ControlReady
                | crate::seat_view::ControlPresentation::Blocked,
            ) if state.can_take_control => {
                self.begin_seat_control_notice(command);
                self.close_palette(window, cx);
                if let Some(view) = view {
                    view.update(cx, crate::seat_view::SeatView::take_control);
                }
                cx.notify();
            }
            (
                PaletteCommandId::HandBackControl,
                crate::seat_view::ControlPresentation::YouHaveControl,
            ) if state.can_hand_back_control => {
                self.begin_seat_control_notice(command);
                self.close_palette(window, cx);
                if let Some(view) = view {
                    view.update(cx, crate::seat_view::SeatView::hand_back);
                }
                cx.notify();
            }
            (PaletteCommandId::TakeControl, _) => {
                self.palette_notice =
                    Some("Take control is not available for this seat right now".to_owned());
            }
            (PaletteCommandId::HandBackControl, _) => {
                self.palette_notice = Some("You don't have control of this seat".to_owned());
            }
            _ => (),
        }
    }

    pub(super) fn activate_palette_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        keyboard_navigation: bool,
    ) {
        if let Some(PaletteResultId::Seat(seat_id)) = self.palette.selected_id()
            && let Some(reason) = selected_seat_unavailability(&self.snapshot, seat_id)
        {
            self.palette_notice = Some(reason.to_owned());
            self.focus_handle.focus(window, cx);
            cx.notify();
            return;
        }
        let Some(effect) = self.palette.handle_key(PaletteKey::Enter) else {
            return;
        };
        match effect {
            PaletteEffect::Close => self.close_palette(window, cx),
            PaletteEffect::Unavailable(reason) => {
                self.palette_notice = Some(reason);
                self.focus_handle.focus(window, cx);
            }
            PaletteEffect::Execute(id) => {
                self.execute_palette_result(id, window, cx, keyboard_navigation);
            }
        }
        cx.notify();
    }

    fn execute_palette_result(
        &mut self,
        id: PaletteResultId,
        window: &mut Window,
        cx: &mut Context<Self>,
        keyboard_navigation: bool,
    ) {
        match id {
            PaletteResultId::PromptCommand(name) => {
                self.execute_prompt_command(&name, window, cx);
            }
            PaletteResultId::PromptCommandRetry => {
                self.palette_notice = None;
                self.refresh_palette_commands(cx);
            }
            PaletteResultId::PromptCommandEmpty | PaletteResultId::PromptCommandDiagnostics => {}
            PaletteResultId::Seat(seat_id) => {
                self.palette.remember_seat(&seat_id);
                self.started_seat_to_select = None;
                self.selected_index = self
                    .snapshot
                    .seats
                    .iter()
                    .position(|seat| seat.id == seat_id);
                if keyboard_navigation && let Some(index) = self.selected_index {
                    focus_roster_seat(&mut self.ui.roster, &mut self.rail_index, index);
                } else if let Some(index) = self.selected_index {
                    self.rail_index = index;
                }
                self.close_palette(window, cx);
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
                self.toggle_sidebar_overlay(window, keyboard_navigation, cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenProjectSwitcher) => {
                self.palette.close();
                self.palette_return_focus = None;
                self.ui.switcher_open = true;
            }
            PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat) => {
                self.open_selected_seat_from_palette(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ClearSearch) => {
                self.palette.set_query("");
                self.palette_notice = None;
            }
            PaletteResultId::Command(
                command @ (PaletteCommandId::OpenHull
                | PaletteCommandId::OpenInbox
                | PaletteCommandId::OpenRoutines
                | PaletteCommandId::OpenUserModel),
            ) => self.open_navigation_destination(command, window, cx),
            PaletteResultId::Command(
                PaletteCommandId::OpenSettings | PaletteCommandId::OpenShortcuts,
            ) => {
                self.open_settings_from_palette(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::NewWork) => {
                self.open_palette_destination(PaletteCommandId::NewWork, window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::UndoFileChanges) => {
                self.request_selected_seat_undo(window, cx);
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
                        runtime_data::new_work::NewWorkComposer::start_from_palette,
                    );
                }
            }
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou) => {
                self.select_next_seat_needing_you(keyboard_navigation);
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::TakeControl) => {
                self.execute_seat_control_action(PaletteCommandId::TakeControl, window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::HandBackControl) => {
                self.execute_seat_control_action(PaletteCommandId::HandBackControl, window, cx);
            }
            PaletteResultId::Command(_) => {
                self.palette_notice = Some("This action is not available yet.".to_owned());
            }
        }
    }

    fn open_settings_from_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(window, cx);
        self.open_settings(window, cx);
    }

    fn open_navigation_destination(
        &mut self,
        command: PaletteCommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    fn execute_prompt_command(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let arguments = prompt_command_arguments(self.palette.query(), name);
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
            self.new_work_notice =
                Some("Connect to Runtime before using project commands".to_owned());
            cx.notify();
        }
    }

    fn open_palette_destination(
        &mut self,
        command: PaletteCommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        match command {
            PaletteCommandId::OpenRoutines => self.open_routines(window, cx),
            PaletteCommandId::OpenUserModel => self.open_user_model(window, cx),
            PaletteCommandId::NewWork => self.open_new_work(window, cx),
            _ => {}
        }
    }

    fn request_selected_seat_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_index.and_then(|index| {
            self.snapshot
                .seats
                .get(index)
                .and_then(|selected| {
                    self.runtime_seats
                        .iter()
                        .find(|seat| seat.seat.to_string() == selected.id)
                })
                .map(|seat| (seat.project, seat.seat))
        });
        self.close_palette(window, cx);
        self.set_destination(AppDestination::Seats, cx);
        let Some((project, seat)) = selected else {
            self.palette_notice = Some("Select a seat first".to_owned());
            cx.notify();
            return;
        };
        let Some(view) = self.seat_view.clone() else {
            self.palette_notice =
                Some("Open the selected seat before undoing file changes".to_owned());
            cx.notify();
            return;
        };
        let requested = view.update(cx, |view, cx| {
            view.request_undo_file_changes_for(project, seat, window, cx)
        });
        if !requested {
            self.palette_notice =
                Some("Open the selected seat before undoing file changes".to_owned());
        }
        cx.notify();
    }

    fn open_selected_seat_from_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(window, cx);
        if self
            .selected_index
            .is_some_and(|index| index < self.snapshot.seats.len())
        {
            self.set_destination(AppDestination::Seats, cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::prompt_command_arguments;
    use crate::palette::{
        PaletteEffect, PaletteKey, PaletteResultId, PaletteState, append_prompt_commands,
    };
    use hull_runtime::commands::CommandRegistry;
    use hull_runtime::skills::SkillRegistry;
    use std::path::Path;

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

    #[test]
    fn shared_discovery_command_keeps_palette_to_new_work_invocation() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../missions/hull-v2/slices/01-skills-and-commands/fixtures");
        let project = fixture.join("project");
        let user = fixture.join("user");
        let skills = SkillRegistry::discover(Some(&project), Some(&user));
        let registry = CommandRegistry::discover(Some(&project), Some(&user), &skills);
        let command = registry
            .entries()
            .iter()
            .find(|entry| entry.name == "review-diff")
            .expect("the shared discovery fixture defines review-diff");
        let mut results = Vec::new();
        append_prompt_commands(&mut results, std::slice::from_ref(command));
        let mut palette = PaletteState::new(results);
        palette.set_query("/review-diff inspect src/main.rs");
        palette.open();

        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(PaletteEffect::Execute(PaletteResultId::PromptCommand(
                "review-diff".to_owned()
            )))
        );
        assert_eq!(
            prompt_command_arguments(palette.query(), "review-diff"),
            "inspect src/main.rs"
        );
        assert!(
            command
                .source
                .as_ref()
                .is_some_and(|source| source.ends_with("project/.agents/commands/review-diff.md"))
        );
    }
}
