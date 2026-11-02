mod results;

#[cfg(test)]
use results::rank_results;
pub use results::{
    Availability, PaletteCommandId, PaletteResult, PaletteResultId, app_palette_results,
    label_match_ranges,
};
pub(crate) use results::{
    app_palette_results_with_control, append_prompt_command_diagnostics,
    append_prompt_command_retry, append_prompt_commands, apply_keymap_shortcuts,
};
use results::{cap_seat_results, visible_results};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaletteKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Escape,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaletteEffect {
    Close,
    Execute(PaletteResultId),
    Unavailable(String),
}

pub struct PaletteState {
    items: Vec<PaletteResult>,
    results: Vec<PaletteResult>,
    query: String,
    cursor_char: usize,
    selected_id: Option<PaletteResultId>,
    recent_seats: Vec<String>,
    seat_overflow: usize,
    is_open: bool,
}

impl PaletteState {
    pub fn new(items: Vec<PaletteResult>) -> Self {
        let (results, seat_overflow) = cap_seat_results(visible_results(&items, "", &[]));
        Self {
            items,
            results,
            query: String::new(),
            cursor_char: 0,
            selected_id: None,
            recent_seats: Vec::new(),
            seat_overflow,
            is_open: false,
        }
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.select_first_available();
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.query.clear();
        self.cursor_char = 0;
        (self.results, self.seat_overflow) =
            cap_seat_results(visible_results(&self.items, "", &self.recent_seats));
        self.selected_id = None;
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn query_with_caret(&self) -> String {
        let byte_index = self
            .query
            .char_indices()
            .nth(self.cursor_char)
            .map_or(self.query.len(), |(index, _)| index);
        format!(
            "{}│{}",
            &self.query[..byte_index],
            &self.query[byte_index..]
        )
    }

    pub fn results(&self) -> &[PaletteResult] {
        &self.results
    }

    pub fn selected_id(&self) -> Option<&PaletteResultId> {
        self.selected_id.as_ref()
    }

    pub fn selected_result(&self) -> Option<&PaletteResult> {
        self.selected_index()
            .and_then(|index| self.results.get(index))
    }

    pub fn result_count(&self) -> usize {
        if !self.query.trim().is_empty()
            && self.results.iter().any(|result| {
                matches!(
                    &result.id,
                    PaletteResultId::Command(PaletteCommandId::ClearSearch)
                )
            })
        {
            return 0;
        }
        self.results.len() + self.seat_overflow
    }

    pub fn seat_overflow_count(&self) -> usize {
        self.seat_overflow
    }

    pub fn seat_overflow_message(&self) -> Option<String> {
        (self.seat_overflow > 0)
            .then(|| format!("{} more seats. Keep typing to narrow.", self.seat_overflow))
    }

    pub fn select_result(&mut self, id: &PaletteResultId) -> bool {
        if self.results.iter().any(|result| &result.id == id) {
            self.selected_id = Some(id.clone());
            true
        } else {
            false
        }
    }

    pub fn remember_seat(&mut self, id: &str) {
        self.recent_seats.retain(|recent| recent != id);
        self.recent_seats.insert(0, id.to_owned());
        self.recent_seats.truncate(5);
        if self.query.is_empty() {
            (self.results, self.seat_overflow) =
                cap_seat_results(visible_results(&self.items, "", &self.recent_seats));
        }
    }

    pub(crate) fn prioritize_running_seats(&mut self, seats: &[crate::fixtures::AppSeat]) {
        for seat in seats
            .iter()
            .filter(|seat| seat.status == crate::fixtures::AppSeatStatus::Running)
        {
            self.remember_seat(&seat.id);
        }
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.cursor_char = self.query.chars().count();
        self.refresh_results();
    }

    pub fn insert_text(&mut self, text: &str) {
        let byte_index = self
            .query
            .char_indices()
            .nth(self.cursor_char)
            .map_or(self.query.len(), |(index, _)| index);
        self.query.insert_str(byte_index, text);
        self.cursor_char += text.chars().count();
        self.refresh_results();
    }

    pub fn backspace(&mut self) {
        if self.cursor_char == 0 {
            return;
        }
        let byte_end = self
            .query
            .char_indices()
            .nth(self.cursor_char)
            .map_or(self.query.len(), |(index, _)| index);
        let byte_start = self
            .query
            .char_indices()
            .nth(self.cursor_char - 1)
            .map_or(0, |(index, _)| index);
        self.query.replace_range(byte_start..byte_end, "");
        self.cursor_char -= 1;
        self.refresh_results();
    }

    pub fn delete_forward(&mut self) {
        let Some((byte_start, character)) = self.query.char_indices().nth(self.cursor_char) else {
            return;
        };
        self.query
            .replace_range(byte_start..byte_start + character.len_utf8(), "");
        self.refresh_results();
    }

    pub fn move_cursor(&mut self, delta: isize) {
        self.cursor_char = self
            .cursor_char
            .saturating_add_signed(delta)
            .min(self.query.chars().count());
    }

    pub fn move_cursor_to_end(&mut self) {
        self.cursor_char = self.query.chars().count();
    }

    pub fn move_cursor_to_start(&mut self) {
        self.cursor_char = 0;
    }

    fn refresh_results(&mut self) {
        (self.results, self.seat_overflow) = cap_seat_results(visible_results(
            &self.items,
            &self.query,
            &self.recent_seats,
        ));
        self.select_first_result();
    }

    pub fn replace_items(&mut self, items: Vec<PaletteResult>) {
        let prior_selection = self.selected_id.clone();
        let prior_index = prior_selection
            .as_ref()
            .and_then(|id| self.results.iter().position(|result| &result.id == id));
        self.items = items;
        (self.results, self.seat_overflow) = cap_seat_results(visible_results(
            &self.items,
            &self.query,
            &self.recent_seats,
        ));
        if let Some(id) = prior_selection.filter(|id| self.results.iter().any(|r| &r.id == id)) {
            self.selected_id = Some(id);
        } else if let Some(index) = prior_index.filter(|_| !self.results.is_empty()) {
            self.selected_id = Some(self.results[index.min(self.results.len() - 1)].id.clone());
        } else {
            self.select_first_available();
        }
    }

    pub fn handle_key(&mut self, key: PaletteKey) -> Option<PaletteEffect> {
        if !self.is_open {
            return None;
        }
        match key {
            PaletteKey::Up => {
                self.move_selection(false);
                None
            }
            PaletteKey::Down => {
                self.move_selection(true);
                None
            }
            PaletteKey::PageUp => {
                self.move_selection_by(-8);
                None
            }
            PaletteKey::PageDown => {
                self.move_selection_by(8);
                None
            }
            PaletteKey::Enter => self.activate_selected(),
            PaletteKey::Escape => {
                self.close();
                Some(PaletteEffect::Close)
            }
        }
    }

    fn move_selection(&mut self, forward: bool) {
        let selected_index = self.selected_index();
        self.selected_id =
            crate::list_nav::step_wrapping(selected_index, self.results.len(), forward)
                .map(|index| self.results[index].id.clone());
    }

    fn move_selection_by(&mut self, delta: isize) {
        // Page keys step from the first row when nothing is selected yet.
        let current = Some(self.selected_index().unwrap_or(0));
        self.selected_id = crate::list_nav::step_clamped(current, self.results.len(), delta)
            .map(|index| self.results[index].id.clone());
    }

    fn selected_index(&self) -> Option<usize> {
        let selected_id = self.selected_id.as_ref()?;
        self.results
            .iter()
            .position(|result| &result.id == selected_id)
    }

    fn activate_selected(&self) -> Option<PaletteEffect> {
        let result = self.selected_result()?;
        match &result.availability {
            Availability::Available => Some(PaletteEffect::Execute(result.id.clone())),
            Availability::Unavailable(reason) => Some(PaletteEffect::Unavailable(reason.clone())),
        }
    }

    fn select_first_available(&mut self) {
        self.selected_id = self
            .results
            .iter()
            .find(|result| result.availability.is_available())
            .or_else(|| self.results.first())
            .map(|result| result.id.clone());
    }

    fn select_first_result(&mut self) {
        self.selected_id = self.results.first().map(|result| result.id.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Availability, PaletteCommandId, PaletteKey, PaletteResult, PaletteResultId, PaletteState,
        app_palette_results, app_palette_results_with_control, append_prompt_command_diagnostics,
        append_prompt_command_retry, append_prompt_commands, rank_results,
    };
    use crate::fixtures::{AppScreen, fixture_snapshot};
    use crate::keymap::{self, ActionId};
    use crate::seat_view::{ControlActionState, ControlPresentation};
    use hull_runtime::commands::{
        CommandDiagnostic, CommandDiagnosticKind, CommandEntry, CommandKind, CommandScope,
    };

    fn result(id: &str, label: &str, detail: &str, available: bool) -> PaletteResult {
        PaletteResult::new(
            PaletteResultId::Seat(id.to_owned()),
            "Test",
            label.to_owned(),
            detail.to_owned(),
            &[],
            None,
            if available {
                Availability::Available
            } else {
                Availability::Unavailable("Unavailable in this fixture".to_owned())
            },
        )
    }

    #[test]
    fn fuzzy_search_is_case_insensitive_and_prefers_prefix_matches() {
        let items = vec![
            result("gapped", "Go to seats", "Open seat roster", true),
            result("prefix", "Seats", "Go to seat roster", true),
            result("miss", "Inbox", "Decision queue", true),
        ];

        let ranked = rank_results(&items, "seat");

        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].id, PaletteResultId::Seat("prefix".to_owned()));
        assert_eq!(ranked[1].id, PaletteResultId::Seat("gapped".to_owned()));
    }

    #[test]
    fn unavailable_matches_sort_after_runnable_items_in_the_same_section() {
        let items = vec![
            result("offline", "Seat Alpha", "Waiting", false),
            result("ready", "Seat Beta", "Waiting", true),
        ];

        let ranked = rank_results(&items, "seat");

        assert_eq!(ranked[0].id, PaletteResultId::Seat("ready".to_owned()));
        assert_eq!(ranked[1].id, PaletteResultId::Seat("offline".to_owned()));
    }

    #[test]
    fn empty_query_keeps_registry_order_and_nonmatches_are_removed() {
        let items = vec![
            result("one", "First", "", true),
            result("two", "Second", "", true),
        ];

        assert_eq!(rank_results(&items, "")[0].id, items[0].id);
        assert_eq!(rank_results(&items, "xyz").as_slice(), &[]);
    }

    #[test]
    fn search_requires_each_word_to_match_label_detail_or_keywords() {
        let mut item = result("one", "Take control", "Selected seat", true);
        item.keywords = vec!["agent".to_owned(), "handoff".to_owned()];

        assert_eq!(rank_results(&[item.clone()], "take handoff").len(), 1);
        assert_eq!(rank_results(&[item], "take nonexistent").as_slice(), &[]);
    }

    #[test]
    fn prompt_commands_show_source_description_and_accept_slash_arguments() {
        let mut results = Vec::new();
        append_prompt_commands(
            &mut results,
            &[
                CommandEntry {
                    name: "review".to_owned(),
                    description: "Review the current change".to_owned(),
                    source: Some(".agents/commands/review.md".into()),
                    kind: CommandKind::Custom,
                    scope: Some(CommandScope::Project),
                    shadowed_sources: vec![".claude/commands/review.md".into()],
                },
                CommandEntry {
                    name: "help".to_owned(),
                    description: "Show available commands".to_owned(),
                    source: None,
                    kind: CommandKind::BuiltIn,
                    scope: None,
                    shadowed_sources: Vec::new(),
                },
            ],
        );

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "/review");
        assert_eq!(results[0].group, "Commands and skills");
        assert!(results[0].detail.contains("Project command"));
        assert!(results[0].detail.contains("Review the current change"));
        assert!(results[0].detail.contains("Also defined in 1 other place"));
        assert_eq!(rank_results(&results, "/review current diff").len(), 1);
    }

    #[test]
    fn prompt_command_name_match_beats_short_description_only_matches() {
        let mut commands = Vec::new();
        append_prompt_commands(
            &mut commands,
            &[
                CommandEntry {
                    name: "review-diff".to_owned(),
                    description: "Review the current change".to_owned(),
                    source: None,
                    kind: CommandKind::Custom,
                    scope: Some(CommandScope::Project),
                    shadowed_sources: Vec::new(),
                },
                CommandEntry {
                    name: "impeccable".to_owned(),
                    description: "A general interface design guide".to_owned(),
                    source: None,
                    kind: CommandKind::Skill,
                    scope: Some(CommandScope::User),
                    shadowed_sources: Vec::new(),
                },
                CommandEntry {
                    name: "polish".to_owned(),
                    description: "Use when reviewing a visual design".to_owned(),
                    source: None,
                    kind: CommandKind::Skill,
                    scope: Some(CommandScope::User),
                    shadowed_sources: Vec::new(),
                },
            ],
        );

        let ranked = rank_results(&commands, "review");

        assert_eq!(ranked.len(), 1);
        assert_eq!(
            ranked[0].id,
            PaletteResultId::PromptCommand("review-diff".to_owned())
        );
        assert_eq!(
            rank_results(&commands, "impeccable")[0].id,
            PaletteResultId::PromptCommand("impeccable".to_owned())
        );
        assert_eq!(
            rank_results(&commands, "visual design")[0].id,
            PaletteResultId::PromptCommand("polish".to_owned())
        );
        assert_eq!(
            commands[0].detail,
            "Project command · Review the current change"
        );
        assert_eq!(
            commands[1].detail,
            "User skill · A general interface design guide"
        );
        assert_eq!(
            commands[2].detail,
            "User skill · Use when reviewing a visual design"
        );
    }

    #[test]
    fn empty_prompt_registry_shows_project_guidance() {
        let mut results = Vec::new();

        append_prompt_commands(&mut results, &[]);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, PaletteResultId::PromptCommandEmpty);
        assert_eq!(results[0].label, "No commands or skills found.");
    }

    #[test]
    fn skipped_definitions_are_explained_without_hiding_valid_commands() {
        let valid = CommandEntry {
            name: "review-diff".to_owned(),
            description: "Review the current change".to_owned(),
            source: Some("project/.agents/commands/review-diff.md".into()),
            kind: CommandKind::Custom,
            scope: Some(CommandScope::Project),
            shadowed_sources: Vec::new(),
        };
        let diagnostics = [CommandDiagnostic {
            source: "project/.agents/commands/bad name.md".into(),
            message: "command filename must use lowercase letters, digits, hyphens or underscores"
                .to_owned(),
            kind: CommandDiagnosticKind::Definition,
        }];
        let mut results = Vec::new();

        append_prompt_commands(&mut results, &[valid]);
        append_prompt_command_diagnostics(&mut results, &diagnostics);

        let diagnostic = results
            .iter()
            .find(|result| result.id == PaletteResultId::PromptCommandDiagnostics)
            .expect("the skipped definition remains discoverable");
        assert_eq!(diagnostic.label, "1 definition skipped");
        let Availability::Unavailable(details) = &diagnostic.availability else {
            panic!("diagnostics cannot be activated as commands");
        };
        assert!(details.contains("bad name.md"));
        assert!(details.contains("lowercase letters"));
        assert_eq!(
            rank_results(&results, "/review")[0].id,
            PaletteResultId::PromptCommand("review-diff".to_owned())
        );
        let mut diagnostic_palette = PaletteState::new(results);
        diagnostic_palette.set_query("malformed");
        diagnostic_palette.open();
        let Some(super::PaletteEffect::Unavailable(details)) =
            diagnostic_palette.handle_key(PaletteKey::Enter)
        else {
            panic!("Enter should explain the skipped definition without running it");
        };
        assert!(details.contains("bad name.md"));
        assert!(details.contains("lowercase letters"));
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "Keeps empty, retry, and diagnostic status cases under shared priority assertions."
    )]
    fn registry_status_rows_remain_visible_with_empty_and_typed_queries() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let base = app_palette_results(&snapshot, None, None);
        let mut baseline = PaletteState::new(base.clone());
        baseline.open();
        let preserves_priority = |palette: &PaletteState| {
            for priority in baseline.results() {
                assert!(
                    palette
                        .results()
                        .iter()
                        .any(|result| result.id == priority.id)
                );
            }
        };

        let mut empty_registry_items = base.clone();
        append_prompt_commands(&mut empty_registry_items, &[]);
        let mut empty_registry = PaletteState::new(empty_registry_items);
        empty_registry.open();
        preserves_priority(&empty_registry);
        assert!(
            empty_registry
                .results()
                .iter()
                .any(|result| result.id == PaletteResultId::PromptCommandEmpty)
        );
        empty_registry.set_query("/review");
        assert!(
            empty_registry
                .results()
                .iter()
                .any(|result| result.id == PaletteResultId::PromptCommandEmpty)
        );
        assert_eq!(empty_registry.result_count(), 0);

        let mut retry_items = base.clone();
        append_prompt_command_retry(&mut retry_items, "registry unavailable");
        let mut retry_palette = PaletteState::new(retry_items);
        retry_palette.open();
        preserves_priority(&retry_palette);
        retry_palette.set_query("/review");
        assert!(
            retry_palette
                .results()
                .iter()
                .any(|result| result.id == PaletteResultId::PromptCommandRetry)
        );
        assert_eq!(retry_palette.result_count(), 0);
        assert!(retry_palette.select_result(&PaletteResultId::PromptCommandRetry));
        assert_eq!(
            retry_palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(
                PaletteResultId::PromptCommandRetry
            ))
        );
        assert!(retry_palette.is_open());

        let mut definitions = base;
        append_prompt_commands(
            &mut definitions,
            &[CommandEntry {
                name: "review".to_owned(),
                description: "Review the current change".to_owned(),
                source: None,
                kind: CommandKind::Custom,
                scope: Some(CommandScope::Project),
                shadowed_sources: Vec::new(),
            }],
        );
        append_prompt_command_diagnostics(
            &mut definitions,
            &[CommandDiagnostic {
                source: "project/.agents/commands/bad name.md".into(),
                message:
                    "command filename must use lowercase letters, digits, hyphens or underscores"
                        .to_owned(),
                kind: CommandDiagnosticKind::Definition,
            }],
        );
        let mut diagnostic_palette = PaletteState::new(definitions);
        diagnostic_palette.open();
        preserves_priority(&diagnostic_palette);
        assert!(
            diagnostic_palette
                .results()
                .iter()
                .any(|result| result.id == PaletteResultId::PromptCommandDiagnostics)
        );
        diagnostic_palette.set_query("no-such-command");
        assert_eq!(diagnostic_palette.result_count(), 0);
        assert!(
            diagnostic_palette
                .results()
                .iter()
                .any(|result| result.id == PaletteResultId::PromptCommandDiagnostics)
        );
        diagnostic_palette.set_query("/review");
        assert!(
            diagnostic_palette
                .results()
                .iter()
                .any(|result| { result.id == PaletteResultId::PromptCommand("review".to_owned()) })
        );
        assert!(
            diagnostic_palette
                .results()
                .iter()
                .any(|result| result.id == PaletteResultId::PromptCommandDiagnostics)
        );
    }

    #[test]
    fn entering_the_retry_row_executes_retry_without_dismissing_palette() {
        let mut results = Vec::new();
        append_prompt_command_retry(&mut results, "registry unavailable");
        let mut palette = PaletteState::new(results);
        palette.open();

        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(
                PaletteResultId::PromptCommandRetry
            ))
        );
        assert!(palette.is_open());
    }

    #[test]
    fn query_cursor_edits_unicode_without_splitting_utf8() {
        let mut state = PaletteState::new(vec![result("one", "One", "", true)]);
        state.set_query("猫a");
        state.move_cursor(-1);
        state.insert_text("é");
        assert_eq!(state.query(), "猫éa");
        state.backspace();
        assert_eq!(state.query(), "猫a");
        state.move_cursor_to_start();
        state.delete_forward();
        assert_eq!(state.query(), "a");
    }

    #[test]
    fn fixture_registry_uses_stable_seat_ids_and_explains_unavailable_actions() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let seat = results
            .iter()
            .find(|item| item.label == "impl")
            .expect("fixture seat should be searchable");
        assert_eq!(seat.id, PaletteResultId::Seat("seat-impl-core".to_owned()));

        assert!(!results
            .iter()
            .any(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat)));
        assert!(
            !results
                .iter()
                .any(|item| { matches!(item.label.as_str(), "Show terminal" | "Show transcript") })
        );

        assert!(results.iter().all(|item| {
            item.shortcut.is_none()
                || matches!(
                    &item.id,
                    PaletteResultId::Command(
                        PaletteCommandId::ToggleSidebar
                            | PaletteCommandId::OpenProjectSwitcher
                            | PaletteCommandId::NewWork
                            | PaletteCommandId::ScheduleWork
                            | PaletteCommandId::StartWork
                            | PaletteCommandId::TakeControl
                            | PaletteCommandId::HandBackControl
                            | PaletteCommandId::OpenInbox
                            | PaletteCommandId::OpenSettings
                            | PaletteCommandId::OpenShortcuts
                            | PaletteCommandId::SwitchProject
                    )
                )
        }));
    }

    #[test]
    fn undo_file_changes_palette_action_requires_an_idle_selected_seat() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Idle;
        let idle = app_palette_results(&snapshot, Some(&selected_id), None);
        let undo = idle
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::UndoFileChanges))
            .expect("Undo stays searchable for the selected seat");
        assert_eq!(undo.label, "Undo file changes");
        assert_eq!(undo.availability, Availability::Available);

        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;
        let running = app_palette_results(&snapshot, Some(&selected_id), None);
        let undo = running
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::UndoFileChanges))
            .expect("Undo remains discoverable while unavailable");
        assert_eq!(
            undo.availability,
            Availability::Unavailable("Available when the seat is idle".to_owned())
        );
    }

    #[test]
    fn empty_palette_surfaces_running_seats_and_selected_seat_actions() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;

        let items = app_palette_results(&snapshot, None, None);
        let mut palette = PaletteState::new(items);
        palette.prioritize_running_seats(&snapshot.seats);
        palette.open();
        assert!(palette.results().iter().any(|item| {
            item.id == PaletteResultId::Seat(selected_id.clone()) && item.group == "Seats"
        }));

        let selected = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::Observing,
                can_take_control: true,
                can_hand_back_control: false,
            }),
        );
        let palette = PaletteState::new(selected);
        assert!(palette.results().iter().any(|item| {
            item.id == PaletteResultId::Command(PaletteCommandId::TakeControl)
                && item.availability == Availability::Available
        }));
        assert!(palette.results().iter().any(|item| {
            item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat)
                && item.availability == Availability::Available
        }));

        let project_home =
            app_palette_results_with_control(&snapshot, Some(&selected_id), None, None);
        let palette = PaletteState::new(project_home);
        let open = palette
            .results()
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat))
            .expect("Open selected seat stays discoverable");
        let take = palette
            .results()
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("Take control stays discoverable for the selected running seat");
        assert_eq!(open.availability, Availability::Available);
        assert_eq!(open.detail, snapshot.seats[0].name);
        assert_eq!(
            take.availability,
            Availability::Unavailable("Open this seat first".to_owned())
        );
        assert_eq!(take.detail, snapshot.seats[0].name);
    }

    #[test]
    fn open_hull_is_searchable_and_activates_as_navigation() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let items = app_palette_results(&snapshot, None, None);
        assert!(
            items
                .iter()
                .any(|item| { item.id == PaletteResultId::Command(PaletteCommandId::OpenHull) })
        );

        let mut palette = PaletteState::new(items);
        palette.set_query("Open Hull");
        palette.open();

        assert_eq!(
            palette.selected_id(),
            Some(&PaletteResultId::Command(PaletteCommandId::OpenHull))
        );
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(PaletteResultId::Command(
                PaletteCommandId::OpenHull
            )))
        );
    }

    #[test]
    fn running_seat_detail_omits_separator_when_age_is_empty() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;
        snapshot.seats[0].age.clear();
        snapshot.seats[0].pod = None;

        let result = app_palette_results(&snapshot, None, None)
            .into_iter()
            .find(|item| item.id == PaletteResultId::Seat(snapshot.seats[0].id.clone()))
            .expect("running seat is listed");

        assert_eq!(result.detail, "Running");
    }

    #[test]
    fn take_control_is_available_while_observing_a_running_seat() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;

        let observing = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::Observing,
                can_take_control: true,
                can_hand_back_control: false,
            }),
        );
        let take = observing
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("Take control remains discoverable");
        let hand_back = observing
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::HandBackControl))
            .expect("Hand back remains discoverable");
        assert_eq!(take.availability, Availability::Available);
        assert_eq!(
            take.shortcut.as_deref(),
            keymap::chord(ActionId::SeatControl)
        );
        assert_eq!(
            hand_back.shortcut.as_deref(),
            keymap::chord(ActionId::SeatControl)
        );
        assert_eq!(
            hand_back.availability,
            Availability::Unavailable("You don't have control".to_owned())
        );
        let mut palette = PaletteState::new(observing);
        palette.set_query("take control");
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(PaletteResultId::Command(
                PaletteCommandId::TakeControl
            )))
        );
    }

    #[test]
    fn blocked_control_action_is_unavailable() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Running;
        let blocked = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::Blocked,
                can_take_control: false,
                can_hand_back_control: false,
            }),
        );
        let mut palette = PaletteState::new(blocked);
        palette.set_query("take control");
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Unavailable(
                "Seat control is not available right now".to_owned()
            ))
        );
    }

    #[test]
    fn hand_back_is_available_only_while_holding_control() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Human;
        let held = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::YouHaveControl,
                can_take_control: false,
                can_hand_back_control: true,
            }),
        );
        let take = held
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("Take control remains discoverable");
        let hand_back = held
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::HandBackControl))
            .expect("Hand back remains discoverable");
        assert_eq!(
            take.availability,
            Availability::Unavailable("You already have control".to_owned())
        );
        assert_eq!(hand_back.availability, Availability::Available);
        let mut palette = PaletteState::new(held);
        palette.set_query("hand back control");
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(PaletteResultId::Command(
                PaletteCommandId::HandBackControl
            )))
        );
    }

    #[test]
    fn hand_back_is_disabled_during_the_handing_back_transition() {
        let mut snapshot = fixture_snapshot(AppScreen::Populated);
        let selected_id = snapshot.seats[0].id.clone();
        snapshot.seats[0].status = crate::fixtures::AppSeatStatus::Human;
        let handing_back = app_palette_results_with_control(
            &snapshot,
            Some(&selected_id),
            None,
            Some(ControlActionState {
                presentation: ControlPresentation::HandingBack,
                can_take_control: false,
                can_hand_back_control: false,
            }),
        );
        let hand_back = handing_back
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::HandBackControl))
            .expect("Hand back remains discoverable during the transition");
        assert_eq!(
            hand_back.availability,
            Availability::Unavailable("Handing back control".to_owned())
        );
    }

    #[test]
    fn routines_navigation_is_available_and_searchable() {
        let results = app_palette_results(
            &fixture_snapshot(AppScreen::Populated),
            None,
            Some("Open New work first"),
        );
        let routine = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenRoutines))
            .expect("Routines navigation command should be registered");

        assert_eq!(routine.label, "Go to Routines");
        assert_eq!(routine.detail, "Open this project's routines");
        assert_eq!(routine.availability, Availability::Available);
        assert_eq!(rank_results(&results, "routines")[0].id, routine.id);
    }

    #[test]
    fn schedule_work_palette_action_is_gated_by_new_work_readiness() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let ready = app_palette_results(&snapshot, None, None);
        let schedule = ready
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::ScheduleWork))
            .expect("Schedule work command should be registered");
        assert_eq!(
            schedule.shortcut.as_deref(),
            keymap::chord(ActionId::ScheduleWork)
        );
        assert_eq!(schedule.availability, Availability::Available);

        let blocked =
            app_palette_results(&snapshot, None, Some("Add a short description of the work"));
        let schedule = blocked
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::ScheduleWork))
            .expect("Schedule work command should remain discoverable");
        assert_eq!(
            schedule.availability,
            Availability::Unavailable("Add a short description of the work".to_owned())
        );
    }

    #[test]
    fn new_work_is_searchable_and_start_explains_when_the_composer_is_closed() {
        let results = app_palette_results(
            &fixture_snapshot(AppScreen::Populated),
            None,
            Some("Open New work first"),
        );
        let new_work = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::NewWork))
            .expect("New work command is registered");
        assert_eq!(new_work.availability, Availability::Available);
        assert_eq!(rank_results(&results, "composer")[0].id, new_work.id);

        let start = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::StartWork))
            .expect("Start command is registered");
        assert_eq!(start.label, "Start");
        assert_eq!(
            start.availability,
            Availability::Unavailable("Open New work first".to_owned())
        );
        assert_eq!(rank_results(&results, "start")[0].id, start.id);
        let mut status_matches = results.clone();
        for seat in status_matches
            .iter_mut()
            .filter(|item| matches!(&item.id, PaletteResultId::Seat(_)))
        {
            seat.detail = "Idle · Not started".to_owned();
        }
        assert_eq!(rank_results(&status_matches, "start")[0].id, start.id);

        let valid = app_palette_results(&fixture_snapshot(AppScreen::Populated), None, None);
        let valid_start = valid
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::StartWork))
            .expect("Start command remains registered");
        assert_eq!(valid_start.availability, Availability::Available);
    }

    #[test]
    fn fixture_registry_explains_no_seats_and_disconnected_runtime() {
        let no_seats = app_palette_results(
            &fixture_snapshot(AppScreen::NoSeats),
            None,
            Some("Open New work first"),
        );
        assert!(!no_seats
            .iter()
            .any(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenSelectedSeat)));
        let take_control = no_seats
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("registered command");
        assert_eq!(
            take_control.availability,
            Availability::Unavailable("No seats in this project".to_owned())
        );

        let snapshot = fixture_snapshot(AppScreen::Disconnected);
        let disconnected = app_palette_results(
            &snapshot,
            Some(&snapshot.seats[0].id),
            Some("Open New work first"),
        );
        let seat_results = disconnected
            .iter()
            .filter(|item| matches!(&item.id, PaletteResultId::Seat(_)))
            .collect::<Vec<_>>();
        assert_eq!(seat_results.len(), snapshot.seats.len());
        assert!(
            seat_results
                .iter()
                .all(|seat| seat.availability == Availability::Available)
        );
        let stale_seat = (*seat_results[0]).clone();
        let mut palette = PaletteState::new(vec![stale_seat.clone()]);
        palette.open();
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(stale_seat.id.clone()))
        );

        let mut single_stale = fixture_snapshot(AppScreen::Populated);
        single_stale.seats.truncate(1);
        single_stale.seats[0].status = crate::fixtures::AppSeatStatus::Stale;
        let single_stale = app_palette_results(&single_stale, None, Some("Open New work first"));
        let single_stale_seat = single_stale
            .iter()
            .find(|item| matches!(&item.id, PaletteResultId::Seat(_)))
            .expect("single stale seat remains in the palette");
        assert_eq!(single_stale_seat.availability, Availability::Available);

        let take_control = disconnected
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::TakeControl))
            .expect("registered command");
        assert_eq!(
            take_control.availability,
            Availability::Unavailable("Runtime disconnected".to_owned())
        );
    }

    #[test]
    fn no_project_open_project_explains_recent_projects_and_unavailable_action() {
        let mut snapshot = fixture_snapshot(AppScreen::NoProject);
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let open_project = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("registered command");

        assert!(open_project.detail.contains("Hull"));
        assert!(open_project.detail.contains("OpenRig"));
        assert!(matches!(
            &open_project.availability,
            Availability::Unavailable(reason) if reason.contains("not available yet")
        ));

        snapshot.recent_projects.clear();
        let results = app_palette_results(&snapshot, None, Some("Open New work first"));
        let open_project = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("registered command");
        assert_eq!(open_project.detail, "Open a project from disk");
    }

    #[test]
    fn thousand_matching_seats_are_capped_with_an_info_row_count() {
        let items = (0..1_000)
            .map(|index| {
                result(
                    &format!("seat-{index:03}"),
                    &format!("Seat {index:03}"),
                    "",
                    true,
                )
            })
            .collect();
        let mut state = PaletteState::new(items);
        state.set_query("seat");

        assert_eq!(state.result_count(), 1_000);
        assert_eq!(
            state
                .results()
                .iter()
                .filter(|item| matches!(item.id, PaletteResultId::Seat(_)))
                .count(),
            50
        );
        assert_eq!(state.seat_overflow_count(), 950);
        assert_eq!(
            state.seat_overflow_message().as_deref(),
            Some("950 more seats. Keep typing to narrow.")
        );

        state.set_query("seat-999");
        assert_eq!(state.seat_overflow_count(), 0);
        assert_eq!(state.results().len(), 1);
    }

    #[test]
    fn selection_stays_on_identity_when_results_reorder() {
        let first = result("first", "Alpha", "", true);
        let second = result("second", "Beta", "", true);
        let mut state = PaletteState::new(vec![first.clone(), second.clone()]);
        state.open();
        state.handle_key(PaletteKey::Down);
        assert_eq!(state.selected_id(), Some(&second.id));

        state.replace_items(vec![second.clone(), first]);

        assert_eq!(state.selected_id(), Some(&second.id));
    }

    #[test]
    fn recently_opened_seats_appear_after_default_actions() {
        let seat = result("seat-a", "Seat A", "Running", true);
        let action = PaletteResult::new(
            PaletteResultId::Command(PaletteCommandId::ToggleSidebar),
            "View",
            "Toggle sidebar".to_owned(),
            "Show sidebar".to_owned(),
            &["sidebar"],
            None,
            Availability::Available,
        );
        let mut state = PaletteState::new(vec![action, seat]);

        state.remember_seat("seat-a");

        assert_eq!(state.results().last().unwrap().group, "Seats");
        assert_eq!(
            state.results().last().unwrap().id,
            PaletteResultId::Seat("seat-a".to_owned())
        );
    }

    #[test]
    fn movement_includes_unavailable_results_and_enter_explains_them() {
        let available = result("available", "Available", "", true);
        let unavailable = result("unavailable", "Unavailable", "", false);
        let mut state = PaletteState::new(vec![available.clone(), unavailable]);
        state.set_query("able");
        state.open();

        state.handle_key(PaletteKey::Down);
        assert_eq!(
            state.selected_id(),
            Some(&PaletteResultId::Seat("unavailable".to_owned()))
        );
        assert_eq!(
            state.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Unavailable(
                "Unavailable in this fixture".to_owned()
            ))
        );
    }

    #[test]
    fn escape_closes_without_executing() {
        let mut state = PaletteState::new(vec![result("one", "One", "", true)]);
        state.open();

        assert_eq!(
            state.handle_key(PaletteKey::Escape),
            Some(super::PaletteEffect::Close)
        );
        assert!(!state.is_open());
    }

    #[test]
    fn no_match_count_excludes_the_clear_search_row() {
        let mut state = PaletteState::new(vec![result("one", "Alpha", "", true)]);
        state.set_query("not-found");

        assert_eq!(state.results().len(), 1);
        assert_eq!(state.result_count(), 0);
    }

    #[test]
    fn query_edits_select_the_first_current_match() {
        let alpha = result("alpha", "Alpha", "", true);
        let beta = result("beta", "Beta", "", true);
        let mut state = PaletteState::new(vec![alpha.clone(), beta.clone()]);
        state.open();
        state.select_result(&beta.id);

        state.insert_text("a");

        assert_eq!(state.selected_id(), Some(&alpha.id));
    }

    #[test]
    fn selected_seat_becoming_stale_cannot_execute_on_enter() {
        let available = result("seat", "Seat Alpha", "Running", true);
        let offline = result("seat", "Seat Alpha", "Stale", false);
        let mut state = PaletteState::new(vec![available.clone()]);
        state.set_query("alpha");
        state.open();
        assert!(state.select_result(&available.id));

        state.replace_items(vec![offline]);

        assert_eq!(
            state.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Unavailable(
                "Unavailable in this fixture".to_owned()
            ))
        );
    }

    #[test]
    fn label_highlights_only_label_matches_and_preserves_unicode_boundaries() {
        use super::label_match_ranges;

        assert_eq!(label_match_ranges("Take control", "take"), vec![0..4]);
        assert_eq!(
            label_match_ranges("Take control", "handoff"),
            Vec::<std::ops::Range<usize>>::new()
        );
        let label = "İstanbul";
        let ranges = label_match_ranges(label, "i");
        assert_eq!(&label[ranges[0].clone()], "İ");
    }
}
