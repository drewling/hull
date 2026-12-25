use super::{
    ActionId, AppDestination, AppShell, Context, KeymapState, ProjectHomeRow, WideFocusTarget,
    Window, consume_palette_enter_key_up, focus_narrow_detail, focus_roster_seat, keymap,
    move_narrow_focus_for_tab, px, roster_handles_vertical_navigation,
    set_keyboard_navigation_active, sidebar_is_visible, step_roster_index, step_wide_focus_target,
};
use crate::palette::PaletteResultId;
use crate::sidebar::Sidebar;

impl AppShell {
    pub(super) fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let normalized_key = key.to_ascii_lowercase();
        let content_enter = self.prepare_content_enter(event, window, cx);
        // Content, Settings, and overlays own Enter; the roster target can be stale.
        let shell_should_defer_enter = normalized_key == "enter"
            && (!self.focus_handle.contains_focused(window, cx)
                || self.main_content_focus.contains_focused(window, cx)
                || (self.destination == AppDestination::Settings
                    && self
                        .settings_view
                        .as_ref()
                        .is_some_and(|settings| settings.read(cx).contains_focus(window, cx))));
        if (matches!(
            normalized_key.as_str(),
            "tab" | "up" | "down" | "left" | "right" | "enter"
        ) && !content_enter
            && !shell_should_defer_enter)
            || (event.keystroke.modifiers.platform && matches!(normalized_key.as_str(), "1" | "2"))
        {
            set_keyboard_navigation_active(&mut self.ui.roster, true);
        }
        // The Settings sidebar is a sibling of the Settings view, so its arrow keys arrive here.
        if self.destination == AppDestination::Settings
            && let Some(settings) = self.settings_view.clone()
            && settings.update(cx, |view, cx| view.handle_nav_key(event, window, cx))
        {
            window.prevent_default();
            return;
        }
        if self.handle_named_shortcut(event, window, cx) {
            return;
        }
        if self.palette_is_open(cx) {
            return;
        }
        if self.handle_page_scroll_key(&normalized_key, window, cx) {
            return;
        }
        if normalized_key == "escape" && !event.is_held && self.ui.roster.sidebar_overlay {
            self.handle_roster_key_down(event, window, cx);
            window.prevent_default();
            return;
        }
        if normalized_key == "escape"
            && !event.is_held
            && (self.sidebar_toggle_focus.is_focused(window)
                || self.overlay_focus_handle.contains_focused(window, cx)
                || self.sidebar_region_focus.contains_focused(window, cx))
        {
            self.main_content_focus.focus(window, cx);
            set_keyboard_navigation_active(&mut self.ui.roster, false);
            window.prevent_default();
            cx.notify();
            return;
        }
        if self.destination == AppDestination::AwayBriefing
            && normalized_key == "escape"
            && !event.is_held
            && event.keystroke.modifiers == gpui::Modifiers::default()
        {
            self.dismiss_away_briefing(window, cx);
            window.prevent_default();
            return;
        }
        if content_enter {
            return;
        }
        if self.destination == AppDestination::HullConversation
            && matches!(normalized_key.as_str(), "up" | "down")
            && !event.keystroke.modifiers.modified()
        {
            let moving_down = normalized_key == "down";
            let focused_seat = self.sidebar.update(cx, |sidebar, sidebar_cx| {
                sidebar.move_focused_seat(moving_down, window, sidebar_cx)
            });
            if let Some(seat_index) = focused_seat {
                focus_roster_seat(&mut self.ui.roster, &mut self.rail_index, seat_index);
                cx.notify();
                window.prevent_default();
                return;
            }
        }
        if matches!(
            self.destination,
            AppDestination::Inbox
                | AppDestination::ProjectInbox(_)
                | AppDestination::HullConversation
        ) {
            if self.destination == AppDestination::HullConversation && normalized_key == "tab" {
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                window.prevent_default();
            }
            return;
        }
        if !shell_should_defer_enter {
            self.handle_roster_key_down(event, window, cx);
        }
    }

    /// Page Up and Page Down scroll what Tab cannot: the loading roster and an open result's report.
    fn handle_page_scroll_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let scroll = if self.snapshot.availability == crate::view_model::RosterAvailability::Loading
        {
            self.ui.loading_scroll_handle.clone()
        } else if self.destination == AppDestination::ProjectHome
            && self.main_content_focus.contains_focused(window, cx)
            && let Some(results) = &self.completed_results
            && results.read(cx).open.is_some()
        {
            results.read(cx).scroll.clone()
        } else {
            return false;
        };

        let offset = scroll.offset();
        let max_offset = scroll.max_offset();
        let page_height = scroll.bounds().size.height;
        let next_offset = match key {
            "pagedown" => gpui::point(offset.x, (offset.y - page_height).max(-max_offset.y)),
            "pageup" => gpui::point(offset.x, (offset.y + page_height).min(px(0.))),
            _ => return false,
        };

        scroll.set_offset(next_offset);
        window.prevent_default();
        cx.notify();
        true
    }

    fn prepare_content_enter(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        // A new press cannot release a palette selection whose Execute arrived late.
        if event.keystroke.key.eq_ignore_ascii_case("enter") && !event.is_held {
            self.ui.palette_enter_key_up_pending = false;
        }
        matches!(
            self.destination,
            AppDestination::AwayBriefing | AppDestination::ProjectHome
        ) && event.keystroke.key.eq_ignore_ascii_case("enter")
            && self.main_content_focus.contains_focused(window, cx)
    }

    pub(super) fn handle_named_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.destination == AppDestination::Settings
            && event.keystroke.modifiers.platform
            && event.keystroke.key.eq_ignore_ascii_case("f")
            && let Some(shortcuts) = &self.settings_view
        {
            shortcuts.update(cx, |view, cx| view.focus_filter(window, cx));
            window.prevent_default();
            return true;
        }

        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenCommandPalette, state))
        {
            self.toggle_palette(window, cx);
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenHull, state))
            && !event.is_held
        {
            self.open_hull_conversation(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::SwitchProject, state))
            && !event.is_held
            && !self.palette_is_open(cx)
        {
            self.sidebar.update(cx, Sidebar::toggle_switcher);
            window.prevent_default();
            cx.notify();
            return true;
        }
        if !self.palette_is_open(cx)
            && cx
                .try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, ActionId::ToggleSidebar, state))
            && !event.is_held
        {
            self.toggle_roster_sidebar(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::NewWork, state))
            && !event.is_held
        {
            self.open_lead_chat(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::StopTeam, state))
            && !event.is_held
            && matches!(
                self.stop_team_state(),
                super::stop_team::StopTeamState::Ready(_)
            )
        {
            self.stop_team(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::ToggleTeamChats, state))
            && !event.is_held
            && self.active_seat_view(cx).is_some()
        {
            self.toggle_team_chats(window, cx);
            window.prevent_default();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenSettings, state))
            && !event.is_held
        {
            self.open_settings(window, cx);
            window.prevent_default();
            return true;
        }
        self.handle_contextual_shortcuts(event, window, cx)
    }

    pub(super) fn open_indexed_destination(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !modifiers.platform || modifiers.control || modifiers.shift || event.is_held {
            return false;
        }
        let Some(index) = event
            .keystroke
            .key
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1))
            .filter(|index| *index < 9)
        else {
            return false;
        };
        if cx.try_global::<KeymapState>().is_some_and(|state| {
            keymap::ACTION_BINDINGS
                .iter()
                .any(|binding| keymap::matches_state(event, binding.id, state))
        }) {
            return false;
        }
        let result = if modifiers.alt {
            self.snapshot
                .seats
                .get(index)
                .map(|seat| PaletteResultId::Seat(seat.seat))
        } else {
            self.sidebar
                .read(cx)
                .projects()
                .iter()
                .filter(|project| project.archived_at.is_none())
                .nth(index)
                .map(|project| PaletteResultId::Project(project.id))
        };
        let Some(result) = result else {
            return false;
        };
        self.execute_palette_result(result, "", true, window, cx);
        window.prevent_default();
        true
    }

    fn handle_contextual_shortcuts(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.handle_project_home_shortcut(event, window, cx)
            || self.handle_open_project_folder_shortcut(event, window, cx)
            || self.handle_zoom_shortcut(event, window, cx)
            || self.handle_inbox_shortcut(event, window, cx)
            || self.handle_away_shortcut(event, window, cx)
    }

    fn handle_project_home_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.destination != AppDestination::ProjectHome
            || self.palette_is_open(cx)
            || !self.main_content_focus.contains_focused(window, cx)
            || event.is_held
            // An open result covers the rows these keys move through.
            || self
                .completed_results
                .as_ref()
                .is_some_and(|results| results.read(cx).open.is_some())
        {
            return false;
        }
        let Some(keymap) = cx.try_global::<KeymapState>() else {
            return false;
        };
        let direction = if keymap::matches_state(event, ActionId::NextProjectHomeRow, keymap) {
            Some(1isize)
        } else if keymap::matches_state(event, ActionId::PreviousProjectHomeRow, keymap) {
            Some(-1)
        } else {
            None
        };
        if let Some(direction) = direction {
            let moved = self
                .project_home_view
                .update(cx, |view, cx| view.move_selection(direction, window, cx));
            if moved {
                window.prevent_default();
                cx.notify();
            }
            return moved;
        }

        let key = &event.keystroke;
        if !key.modifiers.modified() && matches!(key.key.as_str(), "left" | "right") {
            return self.project_home_view.update(cx, |view, cx| {
                view.expand_selected(key.key == "right", window, cx)
            });
        }

        if !keymap::matches_state(event, ActionId::OpenProjectHomeRow, keymap) {
            return false;
        }
        let opened = self
            .project_home_view
            .update(cx, |view, cx| view.open_selected(window, cx));
        if opened {
            window.prevent_default();
        }
        opened
    }

    pub(super) fn on_project_home_event(
        &mut self,
        _: &gpui::Entity<super::project_home_view::ProjectHomeView>,
        event: &super::project_home_view::OpenProjectHomeRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.destination != AppDestination::ProjectHome {
            return;
        }
        let Some(project) = self.project_home.as_ref().map(|home| home.project) else {
            return;
        };
        match event.0 {
            // Missions open in place, so the view never emits them.
            ProjectHomeRow::Mission(_) => {}
            ProjectHomeRow::Question(id) => self.open_notified_decision(project, id, window, cx),
            ProjectHomeRow::Inbox(project) => self.enter_project_inbox(project, window, cx),
        }
    }

    fn handle_away_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.is_held
            || !cx.try_global::<KeymapState>().is_some_and(|state| {
                keymap::matches_state(event, ActionId::OpenAwayBriefing, state)
            })
        {
            return false;
        }
        self.open_away_briefing(window, cx);
        window.prevent_default();
        true
    }

    fn handle_inbox_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.is_held
            || !cx
                .try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, ActionId::OpenInbox, state))
        {
            return false;
        }
        self.enter_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| inbox.focus(window, cx));
        }
        window.prevent_default();
        cx.notify();
        true
    }

    fn handle_open_project_folder_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.is_held
            || !cx.try_global::<KeymapState>().is_some_and(|state| {
                keymap::matches_state(event, ActionId::OpenProjectFolder, state)
            })
        {
            return false;
        }
        self.create_project_from_picker(cx);
        window.prevent_default();
        true
    }

    pub(super) fn handle_key_up(
        &mut self,
        event: &gpui::KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if consume_palette_enter_key_up(
            event.keystroke.key.eq_ignore_ascii_case("enter"),
            &mut self.ui.palette_enter_key_up_pending,
        ) {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn toggle_roster_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar_with_focus(window, cx);
    }

    pub(super) fn move_roster_selection(
        &mut self,
        down: bool,
        wide_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rail_index = step_roster_index(self.rail_index, self.snapshot.seats.len(), down);
        set_keyboard_navigation_active(&mut self.ui.roster, true);
        self.ui.roster.narrow_detail_focus_active = false;
        if !self.ui.roster.sidebar_overlay || !wide_mode {
            self.ui.roster.wide_focus_target = Some(WideFocusTarget::Roster);
        }
        self.overlay_focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn focus_wide_target(
        &self,
        target: WideFocusTarget,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            WideFocusTarget::ProjectSwitcher => self.focus_handle.focus(window, cx),
            WideFocusTarget::Roster => self.overlay_focus_handle.focus(window, cx),
            WideFocusTarget::Detail if reverse => window.focus_prev(cx),
            WideFocusTarget::Detail => window.focus_next(cx),
        }
    }

    pub(super) fn handle_detail_tab(
        &mut self,
        reverse: bool,
        wide_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.destination == AppDestination::Seats
            && self
                .seat_view
                .as_ref()
                .is_some_and(|view| view.read(cx).composer_contains_focus(window, cx))
        {
            if wide_mode {
                self.ui.roster.wide_focus_target = Some(WideFocusTarget::Detail);
            }
            if reverse {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
            cx.notify();
            return;
        }

        if self.destination == AppDestination::ProjectHome {
            if reverse {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.prevent_default();
            cx.notify();
            return;
        }

        if !wide_mode
            && move_narrow_focus_for_tab(
                &mut self.ui.roster,
                reverse,
                self.selected_index.is_some(),
            )
        {
            self.focus_handle.focus(window, cx);
            window.prevent_default();
            cx.notify();
            return;
        }

        if wide_mode
            && self.ui.roster.wide_focus_target != Some(WideFocusTarget::Detail)
            && !self.main_content_focus.contains_focused(window, cx)
        {
            let target = step_wide_focus_target(
                self.ui.roster.wide_focus_target,
                reverse,
                sidebar_is_visible(false, self.ui.roster.sidebar_overlay),
                !self.snapshot.seats.is_empty(),
            );
            self.ui.roster.wide_focus_target = Some(target);
            set_keyboard_navigation_active(&mut self.ui.roster, true);
            self.focus_wide_target(target, reverse, window, cx);
        } else if reverse {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        window.prevent_default();
        cx.notify();
    }

    pub(super) fn handle_roster_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let normalized_key = event.keystroke.key.to_ascii_lowercase();
        let key = normalized_key.as_str();
        let wide_mode = window.bounds().size.width >= px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        match key {
            "up" | "down"
                if !self.snapshot.seats.is_empty()
                    && roster_handles_vertical_navigation(
                        wide_mode,
                        self.ui.roster.wide_focus_target,
                    ) =>
            {
                self.move_roster_selection(key == "down", wide_mode, window, cx);
            }
            "tab" if self.ui.roster.sidebar_overlay => {
                if !self.snapshot.seats.is_empty() {
                    self.rail_index = step_roster_index(
                        self.rail_index,
                        self.snapshot.seats.len(),
                        !event.keystroke.modifiers.shift,
                    );
                    set_keyboard_navigation_active(&mut self.ui.roster, true);
                    self.overlay_focus_handle.focus(window, cx);
                    cx.notify();
                }
            }
            "tab" if !wide_mode => {
                self.handle_detail_tab(event.keystroke.modifiers.shift, false, window, cx);
            }
            "tab" if wide_mode => {
                self.ui.roster.narrow_detail_focus_active = false;
                self.handle_detail_tab(event.keystroke.modifiers.shift, true, window, cx);
            }
            "enter" if !self.snapshot.seats.is_empty() => {
                if wide_mode
                    && self
                        .ui
                        .roster
                        .wide_focus_target
                        .is_some_and(|target| target != WideFocusTarget::Roster)
                {
                    return;
                }
                self.selected_index = Some(self.rail_index);
                self.started_seat_to_select = None;
                self.set_destination(AppDestination::Seats, cx);
                self.sync_seat_view(window, cx);
                if !wide_mode {
                    focus_narrow_detail(&mut self.ui.roster);
                }
                if self.ui.roster.sidebar_overlay {
                    self.ui.roster.sidebar_overlay = false;
                    self.focus_handle.focus(window, cx);
                } else if !wide_mode {
                    self.focus_handle.focus(window, cx);
                }
                cx.notify();
            }
            "escape" if self.ui.roster.sidebar_overlay => {
                self.ui.roster.sidebar_overlay = false;
                self.sidebar_toggle_focus.focus(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }
}
