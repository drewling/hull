use super::{
    ActionId, AppDestination, AppShell, Context, KeymapState, PaletteEffect, PaletteFocusTarget,
    PaletteKey, ProjectHomeRow, ProjectHomeSection, WideFocusTarget, WideSidebarVisibility, Window,
    app_palette_results_with_control, apply_keymap_shortcuts, consume_palette_enter_key_up,
    focus_narrow_detail, keymap, move_narrow_focus_for_tab, px, roster_handles_vertical_navigation,
    schedule_composer_on_next_frame, set_keyboard_navigation_active, sidebar_is_visible,
    step_roster_index, step_wide_focus_target, swallow_held_palette_enter, toggle_sidebar_state,
};

impl AppShell {
    pub(super) fn handle_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let normalized_key = key.to_ascii_lowercase();
        let away_content_enter = self.away_content_owns_enter(event, window, cx);
        if (matches!(
            normalized_key.as_str(),
            "tab" | "up" | "down" | "left" | "right" | "enter"
        ) && !away_content_enter)
            || (event.keystroke.modifiers.platform
                && matches!(normalized_key.as_str(), "1" | "2" | "\\"))
        {
            set_keyboard_navigation_active(&mut self.ui.roster, true);
        }
        if self.swallow_palette_enter_repeat(event, window) {
            return;
        }
        if self.handle_seat_control_shortcut(event, window, cx) {
            return;
        }
        if self.handle_named_shortcut(event, window, cx) {
            return;
        }
        if self.palette.is_open() {
            self.handle_palette_key_down(event, window, cx);
            return;
        }
        if self.destination == AppDestination::AwayBriefing
            && normalized_key == "escape"
            && !event.is_held
            && event.keystroke.modifiers == gpui::Modifiers::default()
            && !self.ui.roster.sidebar_overlay
            && self
                .new_work
                .as_ref()
                .is_none_or(|composer| !composer.read(cx).is_open())
        {
            self.dismiss_away_briefing(window, cx);
            window.prevent_default();
            return;
        }
        if self.handle_loading_scroll_key(&normalized_key, window, cx) {
            return;
        }
        if self.handle_user_model_tab(&normalized_key, event, window, cx) {
            return;
        }
        if away_content_enter {
            return;
        }
        let can_dismiss_import_notice = normalized_key == "escape"
            && !event.is_held
            && self.portable_import_notice.is_some()
            && !self.ui.roster.sidebar_overlay
            && self
                .new_work
                .as_ref()
                .is_none_or(|composer| !composer.read(cx).is_open());
        if matches!(
            self.destination,
            AppDestination::Inbox
                | AppDestination::ProjectInbox(_)
                | AppDestination::HullConversation
        ) {
            let inbox_handles_escape = self.destination.is_inbox()
                && self
                    .inbox
                    .as_ref()
                    .is_some_and(|inbox| inbox.read(cx).shell_should_defer_escape());
            if can_dismiss_import_notice && !inbox_handles_escape {
                self.portable_import_notice = None;
                window.prevent_default();
                cx.notify();
            }
            return;
        }
        self.handle_roster_key_down(event, window, cx);
        if can_dismiss_import_notice {
            self.portable_import_notice = None;
            window.prevent_default();
            cx.notify();
        }
    }

    fn handle_loading_scroll_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.snapshot.screen != crate::fixtures::AppScreen::Loading {
            return false;
        }

        let offset = self.ui.loading_scroll_handle.offset();
        let max_offset = self.ui.loading_scroll_handle.max_offset();
        let page_height = self.ui.loading_scroll_handle.bounds().size.height;
        let next_offset = match key {
            "pagedown" => gpui::point(offset.x, (offset.y - page_height).max(-max_offset.y)),
            "pageup" => gpui::point(offset.x, (offset.y + page_height).min(px(0.))),
            _ => return false,
        };

        self.ui.loading_scroll_handle.set_offset(next_offset);
        window.prevent_default();
        cx.notify();
        true
    }

    fn away_content_owns_enter(
        &self,
        event: &gpui::KeyDownEvent,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        self.destination == AppDestination::AwayBriefing
            && event.keystroke.key.eq_ignore_ascii_case("enter")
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
            && let Some(shortcuts) = &self.shortcuts_view
        {
            shortcuts.update(cx, |view, cx| view.focus_filter(window, cx));
            window.prevent_default();
            return true;
        }

        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::OpenCommandPalette, state))
        {
            if self.palette.is_open() {
                self.close_palette(window, cx);
            } else {
                self.palette_notice = None;
                self.remember_palette_focus(window, cx);
                let selected_id = self
                    .selected_index
                    .and_then(|index| self.snapshot.seats.get(index))
                    .map(|seat| seat.id.as_str());
                let start_work_reason = self
                    .new_work
                    .as_ref()
                    .map_or(Some("Open New work first"), |composer| {
                        composer.read(cx).palette_start_reason()
                    });
                let mut items = app_palette_results_with_control(
                    &self.snapshot,
                    selected_id,
                    start_work_reason,
                    self.selected_control_action_state(cx),
                );
                if let Some(keymap) = cx.try_global::<KeymapState>() {
                    apply_keymap_shortcuts(&mut items, keymap);
                }
                self.palette.replace_items(items);
                self.palette.prioritize_running_seats(&self.snapshot.seats);
                self.palette.open();
                self.refresh_palette_commands(cx);
                self.focus_handle.focus(window, cx);
            }
            cx.notify();
            return true;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::SwitchProject, state))
            && !event.is_held
            && !self.palette.is_open()
            && self
                .new_work
                .as_ref()
                .is_none_or(|composer| !composer.read(cx).is_open())
        {
            self.ui.switcher_open = !self.ui.switcher_open;
            window.prevent_default();
            cx.notify();
            return true;
        }
        if !self.palette.is_open()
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
            self.open_new_work(window, cx);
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
        if self.handle_project_home_shortcut(event, window, cx)
            || self.handle_open_project_folder_shortcut(event, window, cx)
            || self.handle_inbox_shortcut(event, window, cx)
            || self.handle_away_shortcut(event, window, cx)
        {
            return true;
        }
        if self.schedule_shortcut_requested(event, window, cx) {
            window.prevent_default();
            return true;
        }
        false
    }

    fn handle_project_home_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.destination != AppDestination::ProjectHome
            || self.palette.is_open()
            || self
                .new_work
                .as_ref()
                .is_some_and(|composer| composer.read(cx).is_open())
            || !self.main_content_focus.contains_focused(window, cx)
            || event.is_held
        {
            return false;
        }
        let Some(keymap) = cx.try_global::<KeymapState>() else {
            return false;
        };
        let direction = if keymap::matches_state(event, ActionId::NextProjectHomeRow, keymap) {
            Some(1)
        } else if keymap::matches_state(event, ActionId::PreviousProjectHomeRow, keymap) {
            Some(-1)
        } else {
            None
        };
        if let Some(direction) = direction {
            let selected = self
                .project_home
                .as_mut()
                .and_then(|home| home.move_selected_row(direction));
            if let Some(selected) = selected {
                let focus_handle = window
                    .use_keyed_state(selected.focus_key(), cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone();
                focus_handle.focus(window, cx);
                window.prevent_default();
                cx.notify();
                return true;
            }
            return false;
        }

        if !cx.try_global::<KeymapState>().is_some_and(|keymap| {
            keymap::matches_state(event, ActionId::OpenProjectHomeRow, keymap)
        }) {
            return false;
        }
        let Some(selected) = self
            .project_home
            .as_ref()
            .and_then(|home| home.selected_row)
        else {
            return false;
        };
        let focus_handle = window
            .use_keyed_state(selected.focus_key(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        if !focus_handle.is_focused(window) {
            return false;
        }
        match selected {
            ProjectHomeRow::NeedsYou(decision_id) => {
                let Some(project) = self.project_home.as_ref().map(|home| home.project) else {
                    return false;
                };
                self.open_inbox_decision(project, decision_id, window, cx);
            }
            ProjectHomeRow::ActiveWork(task) => {
                let scope = self.project_home.as_ref().and_then(|home| {
                    let ProjectHomeSection::Ready(snapshot) = &home.active_work else {
                        return None;
                    };
                    snapshot
                        .items
                        .iter()
                        .find(|item| item.task == task)
                        .and_then(|item| match &item.scope {
                            hull_core::ViewAvailability::Available(scope) => Some(*scope),
                            _ => None,
                        })
                });
                let Some(scope) = scope else {
                    return false;
                };
                self.open_project_scope(scope, cx);
            }
        }
        window.prevent_default();
        true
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

    pub(super) fn swallow_palette_enter_repeat(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
    ) -> bool {
        if !event.keystroke.key.eq_ignore_ascii_case("enter") {
            return false;
        }
        let palette_open = self.palette.is_open();
        let swallow_repeat = swallow_held_palette_enter(
            event.is_held,
            palette_open,
            &mut self.ui.palette_enter_latched,
        );
        if palette_open || swallow_repeat {
            window.prevent_default();
        }
        swallow_repeat
    }

    pub(super) fn handle_user_model_tab(
        &self,
        normalized_key: &str,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.destination != AppDestination::UserModel {
            return false;
        }
        if normalized_key == "tab" {
            let mut boundary_focused = false;
            if let Some(view) = &self.user_model_view {
                view.update(cx, |view, cx| {
                    boundary_focused =
                        view.focus_tab_stop(event.keystroke.modifiers.shift, window, cx);
                });
            }
            if !boundary_focused {
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
            window.prevent_default();
        }
        true
    }

    pub(super) fn schedule_shortcut_requested(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::ScheduleWork, state))
            || event.is_held
            || !self
                .new_work
                .as_ref()
                .is_some_and(|composer| composer.read(cx).is_open())
        {
            return false;
        }

        if self.palette.is_open() {
            self.close_palette(window, cx);
        }
        if let Some(composer) = self.new_work.clone() {
            schedule_composer_on_next_frame(composer, window);
        }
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
            &mut self.ui.palette_enter_latched,
        ) {
            window.prevent_default();
        }
        if matches!(
            event.keystroke.key.to_ascii_lowercase().as_str(),
            "d" | "shift" | "cmd" | "meta" | "super"
        ) && self.destination == AppDestination::Seats
            && let Some(seat_view) = self.seat_view.as_ref()
            && seat_view.update(cx, |seat_view, cx| {
                seat_view.handle_voice_key_up(&event.keystroke.key, cx)
            })
        {
            window.prevent_default();
            cx.stop_propagation();
        }
        if matches!(
            event.keystroke.key.to_ascii_lowercase().as_str(),
            "d" | "shift" | "cmd" | "meta" | "super"
        ) && self.destination.is_inbox()
            && let Some(inbox) = self.inbox.as_ref()
            && inbox.update(cx, |inbox, cx| {
                inbox.handle_dictate_key_up(&event.keystroke.key, cx)
            })
        {
            window.prevent_default();
            cx.stop_propagation();
        }
        if matches!(
            event.keystroke.key.to_ascii_lowercase().as_str(),
            "d" | "shift" | "cmd" | "meta" | "super"
        ) && let Some(composer) = self.new_work.as_ref()
            && composer.read(cx).is_open()
            && composer.update(cx, |composer, cx| {
                composer.handle_dictate_key_up(&event.keystroke.key, cx)
            })
        {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_palette_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if !event.is_held
            && self
                .new_work
                .as_ref()
                .is_none_or(|composer| !composer.read(cx).is_open())
            && cx
                .try_global::<KeymapState>()
                .is_some_and(|state| keymap::matches_state(event, ActionId::SwitchProject, state))
        {
            self.close_palette(window, cx);
            self.ui.switcher_open = true;
            window.prevent_default();
            cx.notify();
            return;
        }
        if cx
            .try_global::<KeymapState>()
            .is_some_and(|state| keymap::matches_state(event, ActionId::ToggleSidebar, state))
        {
            if !event.is_held {
                self.toggle_sidebar_overlay(window, true, cx);
                cx.notify();
            }
            return;
        }
        if event.keystroke.modifiers.control && key.eq_ignore_ascii_case("p") {
            self.palette.handle_key(PaletteKey::Up);
            self.palette_notice = None;
            cx.notify();
            return;
        }
        if event.keystroke.modifiers.control && key.eq_ignore_ascii_case("n") {
            self.palette.handle_key(PaletteKey::Down);
            self.palette_notice = None;
            cx.notify();
            return;
        }
        if !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.platform
            && let Some(character) = event.keystroke.key_char.as_deref()
            && !character.chars().any(char::is_control)
        {
            self.palette.insert_text(character);
            self.palette_notice = None;
            cx.notify();
            return;
        }
        self.handle_palette_named_key(key, event.is_held, window, cx);
    }

    pub(super) fn handle_palette_named_key(
        &mut self,
        key: &str,
        is_held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key.to_ascii_lowercase().as_str() {
            "up" => self.move_palette_selection(PaletteKey::Up, cx),
            "down" => self.move_palette_selection(PaletteKey::Down, cx),
            "pageup" => self.move_palette_selection(PaletteKey::PageUp, cx),
            "pagedown" => self.move_palette_selection(PaletteKey::PageDown, cx),
            "left" => {
                self.palette.move_cursor(-1);
                cx.notify();
            }
            "right" => {
                self.palette.move_cursor(1);
                cx.notify();
            }
            "home" => {
                self.palette.move_cursor_to_start();
                cx.notify();
            }
            "end" => {
                self.palette.move_cursor_to_end();
                cx.notify();
            }
            "backspace" => {
                self.palette.backspace();
                self.palette_notice = None;
                cx.notify();
            }
            "delete" => {
                self.palette.delete_forward();
                self.palette_notice = None;
                cx.notify();
            }
            "enter" if !is_held => self.activate_palette_selection(window, cx, true),
            "escape" => {
                if matches!(
                    self.palette.handle_key(PaletteKey::Escape),
                    Some(PaletteEffect::Close)
                ) {
                    self.restore_palette_focus(window, cx);
                    self.palette_notice = None;
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    pub(super) fn move_palette_selection(&mut self, key: PaletteKey, cx: &mut Context<Self>) {
        self.palette.handle_key(key);
        self.palette_notice = None;
        cx.notify();
    }

    pub(super) fn toggle_roster_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let narrow = window.bounds().size.width < px(960.);
        let focus_target = toggle_sidebar_state(&mut self.ui.roster, true, narrow);
        match focus_target {
            PaletteFocusTarget::Shell => self.focus_handle.focus(window, cx),
            PaletteFocusTarget::SidebarOverlay => self.overlay_focus_handle.focus(window, cx),
        }
        cx.notify();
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
        if self.ui.roster.sidebar_overlay || wide_mode {
            self.overlay_focus_handle.focus(window, cx);
        }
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
                sidebar_is_visible(
                    false,
                    self.ui.roster.sidebar_overlay,
                    self.ui.roster.wide_sidebar_visibility,
                ),
                !self.snapshot.seats.is_empty()
                    && self.ui.roster.wide_sidebar_visibility == WideSidebarVisibility::Visible,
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
        let wide_mode = window.bounds().size.width >= px(960.);
        match key {
            "up" | "down"
                if !self.snapshot.seats.is_empty()
                    && roster_handles_vertical_navigation(
                        wide_mode,
                        self.ui.roster.wide_sidebar_visibility,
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
                self.focus_handle.focus(window, cx);
                cx.notify();
            }
            _ => {}
        }
    }
}
