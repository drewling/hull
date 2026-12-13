//! Project Home's row selection, focus and scroll. The shell keeps the model and reacts to
//! the events this entity emits.

use super::ProjectHomeRow;
use gpui::{Context, EventEmitter, FocusHandle, ScrollHandle, Window};
use std::collections::HashMap;

/// The selected row was activated with the keyboard.
pub(super) struct OpenProjectHomeRow(pub(super) ProjectHomeRow);

pub(super) struct ProjectHomeView {
    rows: Vec<ProjectHomeRow>,
    /// Outlives its row while a section reloads or fails, so a retry restores it.
    selected: Option<ProjectHomeRow>,
    row_focus: HashMap<ProjectHomeRow, FocusHandle>,
    pub(super) title_focus: FocusHandle,
    pub(super) scroll: ScrollHandle,
}

impl EventEmitter<OpenProjectHomeRow> for ProjectHomeView {}

impl ProjectHomeView {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            rows: Vec::new(),
            selected: None,
            row_focus: HashMap::new(),
            title_focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn row_focus(&self) -> &HashMap<ProjectHomeRow, FocusHandle> {
        &self.row_focus
    }

    /// Keeps one focus handle per current row, plus the selected one.
    pub(super) fn set_rows(&mut self, rows: Vec<ProjectHomeRow>, cx: &mut Context<Self>) {
        if self.rows == rows {
            return;
        }
        self.row_focus
            .retain(|row, _| rows.contains(row) || self.selected == Some(*row));
        for row in &rows {
            self.row_focus
                .entry(*row)
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        self.rows = rows;
    }

    /// Selects and focuses the row `delta` steps from the selection; false when none exists.
    pub(super) fn move_selection(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = self
            .selected
            .and_then(|selected| self.rows.iter().position(|row| *row == selected));
        let Some(index) = crate::list_nav::step_clamped(current, self.rows.len(), delta) else {
            return false;
        };
        let row = self.rows[index];
        self.selected = Some(row);
        self.row_focus[&row].focus(window, cx);
        cx.notify();
        true
    }

    /// Selects `row` and asks the shell to open it; the one path for pointer and keyboard.
    pub(super) fn open(&mut self, row: ProjectHomeRow, cx: &mut Context<Self>) {
        self.selected = Some(row);
        cx.emit(OpenProjectHomeRow(row));
    }

    /// Opens the selected row when it holds focus; false otherwise.
    pub(super) fn open_selected(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.selected.filter(|row| {
            self.row_focus
                .get(row)
                .is_some_and(|f| f.is_focused(window))
        }) else {
            return false;
        };
        self.open(row, cx);
        true
    }
}
