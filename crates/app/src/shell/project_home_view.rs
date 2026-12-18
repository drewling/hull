//! Project Home's row selection, focus and scroll. The shell keeps the model and reacts to
//! the events this entity emits.

use super::ProjectHomeRow;
use crate::project_home::ProjectHomeModel;
use gpui::{Context, EventEmitter, FocusHandle, ScrollHandle, Window};
use hull_core::ProjectId;
use std::collections::HashMap;

/// A current Project Home row was activated.
pub(super) struct OpenProjectHomeRow(pub(super) ProjectHomeRow);

pub(super) struct ProjectHomeView {
    project: Option<ProjectId>,
    rows: Vec<ProjectHomeRow>,
    /// Outlives its row while a section reloads or fails, so a retry restores it.
    selected: Option<ProjectHomeRow>,
    row_focus: HashMap<ProjectHomeRow, FocusHandle>,
    pub(super) title_focus: FocusHandle,
    pub(super) scroll: ScrollHandle,
    pub(super) mission_scroll: ScrollHandle,
    pub(super) slice_scroll: ScrollHandle,
    pub(super) slice_focus: Option<FocusHandle>,
}

impl EventEmitter<OpenProjectHomeRow> for ProjectHomeView {}

impl ProjectHomeView {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            project: None,
            rows: Vec::new(),
            selected: None,
            row_focus: HashMap::new(),
            title_focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            mission_scroll: ScrollHandle::new(),
            slice_scroll: ScrollHandle::new(),
            slice_focus: None,
        }
    }

    pub(super) fn row_focus(&self) -> &HashMap<ProjectHomeRow, FocusHandle> {
        &self.row_focus
    }

    /// Reconciles rows after the Project Home model changes.
    pub(super) fn sync(&mut self, model: Option<&ProjectHomeModel>, cx: &mut Context<Self>) {
        let project = model.map(|model| model.project);
        let project_changed = self.project != project;
        if project_changed {
            self.selected = None;
            self.row_focus.clear();
        }
        self.project = project;
        let rows = model.map_or_else(Vec::new, ProjectHomeModel::selectable_rows);
        if !project_changed && self.rows == rows {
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
    pub(super) fn open(&mut self, row: ProjectHomeRow, cx: &mut Context<Self>) -> bool {
        if !self.rows.contains(&row) {
            return false;
        }
        self.selected = Some(row);
        cx.emit(OpenProjectHomeRow(row));
        true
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
        self.open(row, cx)
    }
}

impl super::AppShell {
    /// Keeps Project Home interaction state aligned with its latest model outside rendering.
    pub(super) fn sync_project_home_rows(&mut self, cx: &mut Context<Self>) {
        if let Some(model) = self.project_home.as_mut()
            && let crate::project_home::ProjectHomeSection::Ready(rows) = &mut model.needs_you
            && let Some(prefs) = cx.try_global::<crate::voice_preferences::VoicePreferences>()
        {
            rows.retain(|row| {
                !prefs.set_aside.contains(&row.request.id)
                    || !crate::decisions::InboxState::can_set_aside(&row.request)
            });
        }
        let model = self.project_home.as_ref();
        self.project_home_view
            .update(cx, |view, cx| view.sync(model, cx));
    }
}
