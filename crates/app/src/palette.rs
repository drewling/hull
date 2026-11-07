mod results;

pub(crate) use results::PaletteDiagnosticDetail;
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
    DiagnosticsToggled,
    CollapseDiagnostics,
}

pub struct PaletteState {
    items: Vec<PaletteResult>,
    results: Vec<PaletteResult>,
    query: String,
    cursor_char: usize,
    selected_id: Option<PaletteResultId>,
    recent_seats: Vec<String>,
    seat_overflow: usize,
    diagnostics_expanded: bool,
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
            diagnostics_expanded: false,
            is_open: false,
        }
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.diagnostics_expanded = false;
        self.select_first_available();
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.query.clear();
        self.cursor_char = 0;
        self.diagnostics_expanded = false;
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

    pub fn diagnostics_expanded(&self) -> bool {
        self.diagnostics_expanded
    }

    pub fn collapse_diagnostics(&mut self) -> bool {
        std::mem::replace(&mut self.diagnostics_expanded, false)
    }

    pub fn result_count(&self) -> usize {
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
            self.set_selected_id(Some(id.clone()));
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
        self.diagnostics_expanded = false;
        (self.results, self.seat_overflow) = cap_seat_results(visible_results(
            &self.items,
            &self.query,
            &self.recent_seats,
        ));
        self.select_first_result();
    }

    pub fn replace_items(&mut self, items: Vec<PaletteResult>) {
        self.diagnostics_expanded = false;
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
            self.set_selected_id(Some(id));
        } else if let Some(index) = prior_index.filter(|_| !self.results.is_empty()) {
            self.set_selected_id(Some(
                self.results[index.min(self.results.len() - 1)].id.clone(),
            ));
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
                if self.collapse_diagnostics() {
                    return Some(PaletteEffect::CollapseDiagnostics);
                }
                self.close();
                Some(PaletteEffect::Close)
            }
        }
    }

    fn move_selection(&mut self, forward: bool) {
        let selected_index = self.selected_index();
        self.set_selected_id(
            crate::list_nav::step_wrapping(selected_index, self.results.len(), forward)
                .map(|index| self.results[index].id.clone()),
        );
    }

    fn move_selection_by(&mut self, delta: isize) {
        // Page keys step from the first row when nothing is selected yet.
        let current = Some(self.selected_index().unwrap_or(0));
        self.set_selected_id(
            crate::list_nav::step_clamped(current, self.results.len(), delta)
                .map(|index| self.results[index].id.clone()),
        );
    }

    fn set_selected_id(&mut self, selected_id: Option<PaletteResultId>) {
        if self.selected_id != selected_id {
            self.diagnostics_expanded = false;
        }
        self.selected_id = selected_id;
    }

    fn selected_index(&self) -> Option<usize> {
        let selected_id = self.selected_id.as_ref()?;
        self.results
            .iter()
            .position(|result| &result.id == selected_id)
    }

    fn activate_selected(&mut self) -> Option<PaletteEffect> {
        if matches!(
            self.selected_id.as_ref(),
            Some(PaletteResultId::PromptCommandDiagnostics)
        ) {
            self.diagnostics_expanded = !self.diagnostics_expanded;
            return Some(PaletteEffect::DiagnosticsToggled);
        }
        let result = self.selected_result()?;
        match &result.availability {
            Availability::Available => Some(PaletteEffect::Execute(result.id.clone())),
            Availability::Unavailable(reason) => Some(PaletteEffect::Unavailable(reason.clone())),
        }
    }

    fn select_first_available(&mut self) {
        self.set_selected_id(
            self.results
                .iter()
                .find(|result| result.availability.is_available())
                .or_else(|| self.results.first())
                .map(|result| result.id.clone()),
        );
    }

    fn select_first_result(&mut self) {
        self.set_selected_id(self.results.first().map(|result| result.id.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Availability, PaletteCommandId, PaletteKey, PaletteResult, PaletteResultId, PaletteState,
        app_palette_results, app_palette_results_with_control, append_prompt_command_retry,
        append_prompt_commands, rank_results, visible_results,
    };
    use crate::fixtures::{AppScreen, fixture_snapshot};
    use crate::keymap::{self, ActionId};
    use crate::seat_view::{ControlActionState, ControlPresentation};
    use hull_runtime::commands::{CommandEntry, CommandKind, CommandScope};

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

    fn diagnostic_result() -> PaletteResult {
        PaletteResult::new(
            PaletteResultId::PromptCommandDiagnostics,
            "Commands and skills",
            "2 definitions skipped".to_owned(),
            "Check the command and skill definitions.".to_owned(),
            &[],
            None,
            Availability::Unavailable("stored diagnostic details".to_owned()),
        )
    }

    #[test]
    fn skipped_definition_details_preserve_stored_paths_reasons_and_order() {
        use hull_runtime::commands::{CommandDiagnostic, CommandDiagnosticKind};

        let diagnostics = [
            CommandDiagnostic {
                source: ".agents/commands/Bad.md".into(),
                message: "filename must be lowercase".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
            CommandDiagnostic {
                source: ".claude/skills/duplicate/SKILL.md".into(),
                message: "shadowed by a higher-priority definition".to_owned(),
                kind: CommandDiagnosticKind::Definition,
            },
            CommandDiagnostic {
                source: "project/.agents".into(),
                message: "some files could not be scanned".to_owned(),
                kind: CommandDiagnosticKind::IncompleteDiscovery,
            },
        ];
        let mut results = Vec::new();

        super::append_prompt_command_diagnostics(&mut results, &diagnostics);

        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].diagnostic_details,
            [
                super::PaletteDiagnosticDetail {
                    path: ".agents/commands/Bad.md".to_owned(),
                    reason: "filename must be lowercase".to_owned(),
                },
                super::PaletteDiagnosticDetail {
                    path: ".claude/skills/duplicate/SKILL.md".to_owned(),
                    reason: "shadowed by a higher-priority definition".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn skipped_definition_details_toggle_and_escape_collapses_before_close() {
        let mut state = PaletteState::new(vec![diagnostic_result()]);
        state.open();
        assert!(state.select_result(&PaletteResultId::PromptCommandDiagnostics));

        assert_eq!(
            state.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::DiagnosticsToggled)
        );
        assert!(state.diagnostics_expanded());
        assert_eq!(
            state.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::DiagnosticsToggled)
        );
        assert!(!state.diagnostics_expanded());

        state.handle_key(PaletteKey::Enter);
        assert_eq!(
            state.handle_key(PaletteKey::Escape),
            Some(super::PaletteEffect::CollapseDiagnostics)
        );
        assert!(state.is_open());
        assert!(!state.diagnostics_expanded());
        assert_eq!(
            state.handle_key(PaletteKey::Escape),
            Some(super::PaletteEffect::Close)
        );
        assert!(!state.is_open());
    }

    #[test]
    fn diagnostic_details_collapse_when_selection_moves() {
        let mut state = PaletteState::new(vec![
            result("before", "Before", "Before details", true),
            diagnostic_result(),
            result("after", "After", "After details", true),
        ]);
        state.open();
        assert!(state.select_result(&PaletteResultId::PromptCommandDiagnostics));
        state.handle_key(PaletteKey::Enter);
        assert!(state.diagnostics_expanded());
        state.handle_key(PaletteKey::Down);
        assert!(!state.diagnostics_expanded());
        assert_ne!(
            state.selected_id(),
            Some(&PaletteResultId::PromptCommandDiagnostics)
        );
    }

    #[test]
    fn fuzzy_search_is_case_insensitive_and_filters_nonmatches() {
        let items = vec![
            result("gapped", "Go to seats", "Open seat roster", true),
            result("prefix", "Seats", "Go to seat roster", true),
            result("miss", "Inbox", "Decision queue", true),
        ];

        let ranked = rank_results(&items, "seat");

        assert_eq!(ranked.len(), 2);
    }

    #[test]
    fn search_requires_each_word_to_match_label_detail_or_keywords() {
        let mut item = result("one", "Take control", "Selected seat", true);
        item.keywords = vec!["agent".to_owned(), "handoff".to_owned()];

        assert_eq!(rank_results(&[item.clone()], "take handoff").len(), 1);
        assert_eq!(rank_results(&[item], "take nonexistent").as_slice(), &[]);
    }

    #[test]
    fn no_match_search_has_no_action_and_can_be_edited_back_to_results() {
        let mut palette = PaletteState::new(vec![
            result("seat", "Take control", "Selected seat", true),
            diagnostic_result(),
        ]);
        palette.open();
        palette.set_query("x");

        assert!(palette.results().is_empty());
        assert_eq!(palette.result_count(), 0);
        assert_eq!(palette.selected_id(), None);
        assert_eq!(palette.selected_result(), None);
        assert_eq!(palette.handle_key(PaletteKey::Enter), None);
        assert!(palette.is_open());

        palette.backspace();

        assert_eq!(palette.query(), "");
        assert!(palette.is_open());
        assert_eq!(
            palette.selected_id(),
            Some(&PaletteResultId::Seat("seat".to_owned()))
        );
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
    #[allow(
        clippy::too_many_lines,
        reason = "Keeps empty, retry, and diagnostic status cases under shared priority assertions."
    )]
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
                    )
                )
        }));
    }

    #[test]
    fn open_folder_palette_action_is_executable() {
        let snapshot = fixture_snapshot(AppScreen::Populated);
        let mut palette = PaletteState::new(app_palette_results(&snapshot, None, None));
        palette.set_query("folder");
        palette.open();

        let open_project = palette
            .results()
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("Open folder remains discoverable");
        assert_eq!(open_project.label, "Open folder");
        assert_eq!(open_project.availability, Availability::Available);
        assert_eq!(
            palette.handle_key(PaletteKey::Enter),
            Some(super::PaletteEffect::Execute(PaletteResultId::Command(
                PaletteCommandId::OpenProject
            )))
        );
    }

    #[test]
    fn fresh_store_keeps_open_folder_first_and_explains_project_bound_commands() {
        const REASON: &str = "Open a project folder first.";

        let results = app_palette_results(&fixture_snapshot(AppScreen::NoProject), None, None);
        let open_folder = results
            .iter()
            .find(|item| item.id == PaletteResultId::Command(PaletteCommandId::OpenProject))
            .expect("Open folder remains registered without a project");
        assert_eq!(open_folder.label, "Open folder");
        assert_eq!(open_folder.availability, Availability::Available);

        for command in [
            PaletteCommandId::NewWork,
            PaletteCommandId::ScheduleWork,
            PaletteCommandId::StartWork,
            PaletteCommandId::OpenRoutines,
            PaletteCommandId::NextSeatNeedingYou,
            PaletteCommandId::FocusSeatList,
            PaletteCommandId::OpenSelectedSeat,
            PaletteCommandId::TakeControl,
            PaletteCommandId::HandBackControl,
            PaletteCommandId::PauseDelivery,
            PaletteCommandId::ResumeDelivery,
            PaletteCommandId::StopWork,
        ] {
            let item = results
                .iter()
                .find(|item| item.id == PaletteResultId::Command(command))
                .unwrap_or_else(|| panic!("{command:?} remains discoverable without a project"));
            assert_eq!(item.detail, REASON, "{command:?} detail");
            assert_eq!(
                item.availability,
                Availability::Unavailable(REASON.to_owned()),
                "{command:?} availability"
            );
        }

        let empty = visible_results(&results, "", &[]);
        assert_eq!(empty.first().map(|item| &item.id), Some(&open_folder.id));
        assert!(
            empty
                .first()
                .is_some_and(|item| item.availability.is_available())
        );

        for query in ["folder", "open", "project", "new"] {
            let visible = visible_results(&results, query, &[]);
            let folder_index = visible
                .iter()
                .position(|item| item.id == open_folder.id)
                .unwrap_or_else(|| panic!("Open folder matches {query:?}"));
            if query == "new" {
                let first_unavailable = visible
                    .iter()
                    .position(|item| !item.availability.is_available())
                    .expect("New work stays listed as unavailable");
                assert!(folder_index < first_unavailable);
            }
        }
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
}
