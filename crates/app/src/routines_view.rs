//! Project-scoped routines list. Runtime owns recurrence expansion and next-run truth.

mod commands;
mod editor;
mod loading;
mod presentation;

use presentation::{
    EditorKeyAction, edited_recurring_recurrence, editor_key_action, make_recurrence, parse_clock,
    recurrence_time, unchanged_one_off,
};
use std::{collections::HashMap, rc::Rc};

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use hull_core::{
    CommandId, MissedRunPolicy, NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition,
    OccurrenceId, OccurrenceKey, OccurrenceTiming, PinnedRoutineWork, ProjectId, Recurrence,
    RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, TaskId, Timestamp, ValidatedZone,
    WakeId,
};
use hull_core::{
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RunRoutineNowInput,
    SetRoutinePausedInput,
};

use crate::components::DIALOG_WIDTH;
use crate::components::{empty_state, error_state, loading_state};
use crate::runtime_data::ProjectLoadError;
use crate::runtime_data::routines::{RoutinePagingState, RoutinesViewState};
use crate::runtime_data::{ProjectCommandError, ProjectSelection, RuntimeProjectData};
use crate::theme::{
    BODY_SIZE, CONTROL_HEIGHT_SM, META_SIZE, STATUS_DOT_SIZE, SURFACE_RADIUS, TITLE_SIZE, spacing,
};

const ROUTINE_NEXT_RUN_WIDTH: f32 = 156.0;
const ROUTINE_SEAT_MAX_WIDTH: f32 = 120.0;
const ROUTINE_TITLE_MAX_WIDTH: f32 = 220.0;
const ROUTINES_MAX_WIDTH: f32 = 1120.;
const ROUTINES_EDITOR_MAX_WIDTH: f32 = 520.;
const ROUTINES_WINDOW_SIDE_GUTTER: f32 = 48.;

pub(crate) fn editor_tab_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("tab", gpui::NoAction, Some("RoutineEditor > Input")),
        gpui::KeyBinding::new("shift-tab", gpui::NoAction, Some("RoutineEditor > Input")),
    ]
}

pub(crate) enum RoutinesEvent {
    ShowProjectHome,
}

impl gpui::EventEmitter<RoutinesEvent> for RoutinesView {}

pub(crate) struct RoutinesView {
    data: RuntimeProjectData,
    window_handle: gpui::AnyWindowHandle,
    selection: ProjectSelection,
    state: RoutinesViewState,
    seat_names: HashMap<SeatId, String>,
    load_task: Option<Task<()>>,
    instruction_load_task: Option<Task<()>>,
    instruction_loaded: bool,
    instruction_editable: bool,
    declared_result: Option<DeclaredResultDetail>,
    declared_result_task: Option<Task<()>>,
    pending_command: Option<PendingCommand>,
    accepted_runs: HashMap<RoutineId, AcceptedRoutineRun>,
    pending_author: Option<PendingAuthor>,
    mutation_busy: bool,
    mutation_error: Option<&'static str>,
    revision_conflict: Option<RevisionConflictNotice>,
    conflict_draft: Option<ConflictDraft>,
    edit_base_state: EditBaseState,
    editor_open: bool,
    focus_title_after_open: bool,
    editor_focus: FocusHandle,
    editor_return: Option<EditorReturnTarget>,
    editing: Option<RoutineDefinition>,
    confirm_delete: Option<RoutineDefinition>,
    editor_error: Option<&'static str>,
    outcome_input: Entity<InputState>,
    instruction_input: Entity<TextareaState>,
    time_input: Entity<InputState>,
    _outcome_subscription: Subscription,
    _instruction_subscription: Subscription,
    _time_subscription: Subscription,
    selected_target: Option<SeatId>,
    weekly: Option<bool>,
    frequency_change: FrequencyChange,
    #[cfg(test)]
    routine_load_gate: Option<std::sync::Arc<(tokio::sync::Notify, tokio::sync::Notify)>>,
}

#[derive(Clone, Copy)]
struct AcceptedRoutineRun {
    selection: ProjectSelection,
    routine: RoutineId,
    occurrence: OccurrenceId,
}

fn accepted_run_is_queued(
    accepted_run: Option<AcceptedRoutineRun>,
    selection: ProjectSelection,
    routine: RoutineId,
    last_run: Option<hull_core::RoutineLastRun>,
) -> bool {
    accepted_run.is_some_and(|accepted| {
        accepted.selection == selection
            && accepted.routine == routine
            && !last_run
                .is_some_and(|run| run.routine == routine && run.occurrence == accepted.occurrence)
    })
}

fn run_now_blocked_reason(command_busy: bool, queued: bool) -> Option<&'static str> {
    if queued {
        Some("A Run now request is already waiting for this routine.")
    } else if command_busy {
        Some("Finish or retry the current routine change before running another.")
    } else {
        None
    }
}

fn command_submission_allowed(
    mutation_busy: bool,
    author_pending: bool,
    pending_matches: bool,
) -> bool {
    !mutation_busy && !author_pending && pending_matches
}

enum EditorReturnTarget {
    Focus(FocusHandle),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RevisionConflictStage {
    Refreshing,
    Refreshed,
    RefreshFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditBaseState {
    Current,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RevisionConflictNotice {
    stage: RevisionConflictStage,
    edited_routine: Option<RoutineId>,
    edit_rebased: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FrequencyChange {
    #[default]
    Unchanged,
    UserSelected,
}

struct DeclaredResultDetail {
    selection: ProjectSelection,
    routine: RoutineId,
    last_run: hull_core::RoutineLastRun,
    load: DeclaredResultLoad,
}

enum DeclaredResultLoad {
    Loading,
    Loaded(Result<DeclaredResultPages, ProjectLoadError>),
}

struct DeclaredResultPages {
    value: DeclaredResultValue,
    outcome_revision: Option<u64>,
    total_text_bytes: u64,
    next_cursor: Option<hull_core::WorkOutcomeCursor>,
    evidence: Vec<hull_core::ArtifactRef>,
    total_evidence: u64,
    loading_more: bool,
    error: Option<DeclaredResultPageError>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeclaredResultPageError {
    Request,
    Changed,
}

#[derive(Debug, PartialEq, Eq)]
enum DeclaredResultValue {
    Text(String),
    NoDeclaration,
    DifferentSource,
    BindingMismatch,
}

fn declared_result_value(
    project: ProjectId,
    routine: RoutineId,
    last_run: hull_core::RoutineLastRun,
    page: Option<&hull_core::WorkOutcomePage>,
) -> DeclaredResultValue {
    if last_run.project != project || last_run.routine != routine {
        return DeclaredResultValue::BindingMismatch;
    }
    let Some(page) = page else {
        return DeclaredResultValue::NoDeclaration;
    };
    if page.project != project || page.task != last_run.task {
        return DeclaredResultValue::BindingMismatch;
    }
    if page.kind != hull_core::WorkOutcomeKind::Completion || page.source_task != last_run.task {
        return DeclaredResultValue::DifferentSource;
    }
    DeclaredResultValue::Text(page.text.clone())
}

fn frequency_for_recurrence(recurrence: &Recurrence) -> Option<bool> {
    match recurrence {
        Recurrence::Weekly { .. } => Some(true),
        Recurrence::Daily { .. } => Some(false),
        Recurrence::OneOff { .. } => None,
    }
}

fn reconcile_unmodified_frequency(
    frequency_change: FrequencyChange,
    weekly: &mut Option<bool>,
    recurrence: &Recurrence,
) {
    if frequency_change == FrequencyChange::Unchanged {
        *weekly = frequency_for_recurrence(recurrence);
    }
}

#[derive(Clone)]
struct ConflictDraft {
    editing: RoutineDefinition,
    selected_target: Option<SeatId>,
    weekly: Option<bool>,
    frequency_change: FrequencyChange,
    title: String,
    time: String,
    instruction: String,
    instruction_editable: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum PendingCommand {
    Pause(SetRoutinePausedInput),
    Delete(DeleteRoutineInput),
    RunNow(RunRoutineNowInput),
    Create(CreateRoutineInput),
    Edit(EditRoutineInput),
}

#[derive(Clone)]
struct PendingAuthor {
    selection: ProjectSelection,
    request: CommandId,
    instruction: String,
    target: SeatId,
    title: String,
    recurrence: Recurrence,
    editing: Option<RoutineDefinition>,
}

impl RoutinesView {
    fn commands_blocked(&self) -> bool {
        self.mutation_busy || self.pending_command.is_some() || self.pending_author.is_some()
    }

    fn editor_save_blocked(&self) -> bool {
        self.mutation_busy
            || !self.instruction_loaded
            || self.pending_command.as_ref().is_some_and(|command| {
                !matches!(command, PendingCommand::Create(_) | PendingCommand::Edit(_))
            })
    }

    fn can_submit_command(&self, command: &PendingCommand) -> bool {
        command_submission_allowed(
            self.mutation_busy,
            self.pending_author.is_some()
                && !matches!(command, PendingCommand::Create(_) | PendingCommand::Edit(_)),
            self.pending_command
                .as_ref()
                .is_none_or(|pending| pending == command),
        )
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        seat_names: HashMap<SeatId, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let outcome_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Name this routine"));
        let instruction_input =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work to run"));
        let time_input = cx.new(|cx| InputState::new(window, cx).placeholder("09:00"));
        let outcome_subscription =
            cx.subscribe_in(&outcome_input, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    view.discard_failed_save(window, cx);
                    cx.notify();
                }
            });
        let instruction_subscription =
            cx.subscribe_in(&instruction_input, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    view.discard_failed_save(window, cx);
                    cx.notify();
                }
            });
        let time_subscription =
            cx.subscribe_in(&time_input, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    view.discard_failed_save(window, cx);
                    cx.notify();
                }
            });
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let view = Self {
            data,
            window_handle: window.window_handle(),
            selection,
            state: RoutinesViewState::default(),
            seat_names,
            load_task: None,
            instruction_load_task: None,
            instruction_loaded: true,
            instruction_editable: true,
            declared_result: None,
            declared_result_task: None,
            pending_command: None,
            accepted_runs: HashMap::new(),
            pending_author: None,
            mutation_busy: false,
            mutation_error: None,
            revision_conflict: None,
            conflict_draft: None,
            edit_base_state: EditBaseState::Current,
            editor_open: false,
            focus_title_after_open: false,
            editor_focus: cx.focus_handle(),
            editor_return: None,
            editing: None,
            confirm_delete: None,
            editor_error: None,
            outcome_input,
            instruction_input,
            time_input,
            _outcome_subscription: outcome_subscription,
            _instruction_subscription: instruction_subscription,
            _time_subscription: time_subscription,
            selected_target: None,
            weekly: None,
            frequency_change: FrequencyChange::Unchanged,
            #[cfg(test)]
            routine_load_gate: None,
        };
        let mut view = view;
        view.reload(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        seat_names: HashMap<SeatId, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.selection.project() != data.project();
        self.data = data;
        self.seat_names = seat_names;
        if changed {
            use gpui_component::WindowExt as _;
            window.remove_notification::<Self>(cx);
            self.editor_open = false;
            self.editing = None;
            self.instruction_load_task = None;
            self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
            self.state = RoutinesViewState::default();
            self.pending_command = None;
            self.accepted_runs.clear();
            self.pending_author = None;
            self.confirm_delete = None;
            self.mutation_busy = false;
            self.mutation_error = None;
            self.revision_conflict = None;
            self.conflict_draft = None;
            self.edit_base_state = EditBaseState::Current;
            self.reload(cx);
        } else {
            cx.notify();
        }
    }
}
fn clock_label(hour: i8, minute: i8) -> String {
    let hour = i32::from(hour);
    let minute = i32::from(minute);
    let display_hour = match hour % 12 {
        0 => 12,
        hour => hour,
    };
    format!(
        "{display_hour}:{minute:02} {}",
        if hour < 12 { "AM" } else { "PM" }
    )
}

#[cfg(test)]
mod tests;
