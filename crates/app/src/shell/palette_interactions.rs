#[allow(clippy::wildcard_imports)]
use super::*;

impl AppShell {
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
            cx.notify();
            return;
        }
        let Some(effect) = self.palette.handle_key(PaletteKey::Enter) else {
            return;
        };
        match effect {
            PaletteEffect::Close => self.close_palette(window, cx),
            PaletteEffect::Unavailable(reason) => self.palette_notice = Some(reason),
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
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::ClearSearch) => {
                self.palette.set_query("");
                self.palette_notice = None;
            }
            PaletteResultId::Command(PaletteCommandId::OpenInbox) => {
                self.close_palette(window, cx);
                self.destination = AppDestination::Inbox;
                self.initialize_inbox(window, cx);
                if let Some(inbox) = &self.inbox {
                    inbox.update(cx, |inbox, cx| inbox.focus(window, cx));
                }
            }
            PaletteResultId::Command(PaletteCommandId::OpenRoutines) => {
                self.close_palette(window, cx);
                self.open_routines(window, cx);
            }
            PaletteResultId::Command(PaletteCommandId::OpenUserModel) => {
                self.close_palette(window, cx);
                self.open_user_model(window, cx);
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
                        runtime_data::new_work::NewWorkComposer::start_from_palette,
                    );
                }
            }
            PaletteResultId::Command(PaletteCommandId::PreviewSampleVoiceDraft) => {
                self.close_palette(window, cx);
                self.open_new_work(window, cx);
                if let Some(composer) = &self.new_work {
                    composer.update(cx, |composer, cx| {
                        composer.preview_sample_voice_from_palette(window, cx);
                    });
                }
            }
            PaletteResultId::Command(PaletteCommandId::NextSeatNeedingYou) => {
                self.select_next_seat_needing_you(keyboard_navigation);
                self.close_palette(window, cx);
            }
            PaletteResultId::Command(_) => {
                self.palette_notice = Some("This action is not available yet.".to_owned());
            }
        }
    }
}
