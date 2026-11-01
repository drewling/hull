mod results;

pub use results::{
    Availability, PaletteCommandId, PaletteResult, PaletteResultId, app_palette_results,
    label_match_ranges,
};
pub(crate) use results::{
    app_palette_results_with_control, append_prompt_commands, apply_keymap_shortcuts,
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
            && self.results.len() == 1
            && matches!(
                &self.results[0].id,
                PaletteResultId::Command(PaletteCommandId::ClearSearch)
            )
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
    
    
    
    
    






























































}
