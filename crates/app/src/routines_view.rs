//! Project-scoped routines list. Runtime owns recurrence expansion and next-run truth.

mod commands;
mod editor;
mod loading;
mod presentation;

use presentation::{
    EditorKeyAction, edited_recurring_recurrence, editor_key_action, make_recurrence, parse_clock,
    recurrence_time, unchanged_one_off,
};
#[cfg(test)]
use presentation::{append_zone_label, last_run_display, short_zone_label};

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
    OccurrenceId, OccurrenceKey, OccurrenceTiming, PinnedRoutineWork, ProjectId, QueueItemId,
    Recurrence, RoutineDefinition, RoutineId, RoutineRevision, RunId, Scope, SeatId, TaskId,
    Timestamp, ValidatedZone, WakeId, format_local_timestamp,
};
use hull_runtime::{
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RunRoutineNowInput,
    SetRoutinePausedInput,
};
use hull_runtime::{RoutineNextRunPreview, WorkSnapshot};

use crate::components::{empty_state, error_state, loading_state};
use crate::shell::runtime_data::ProjectLoadError;
use crate::shell::runtime_data::routines::{RoutinePagingState, RoutinesViewState};
use crate::shell::runtime_data::{ProjectCommandError, ProjectSelection, RuntimeProjectData};
use crate::{
    shell::AppShell,
    theme::{
        BODY_SIZE, CONTROL_HEIGHT_SM, DIALOG_WIDTH, META_SIZE, ROUTINE_NEXT_RUN_WIDTH,
        ROUTINE_SEAT_MAX_WIDTH, ROUTINE_TITLE_MAX_WIDTH, STATUS_DOT_SIZE, SURFACE_RADIUS,
        TITLE_SIZE, Theme, spacing,
    },
};

const ROUTINES_MAX_WIDTH: f32 = 1120.;
const ROUTINES_EDITOR_MAX_WIDTH: f32 = 520.;
const ROUTINES_WINDOW_SIDE_GUTTER: f32 = 48.;

pub(crate) fn is_routine_revision_conflict(error: &ProjectCommandError) -> bool {
    matches!(error, ProjectCommandError::Runtime(error) if error.is_revision_conflict())
}

pub(crate) fn editor_tab_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("tab", gpui::NoAction, Some("RoutineEditor > Input")),
        gpui::KeyBinding::new("shift-tab", gpui::NoAction, Some("RoutineEditor > Input")),
    ]
}

pub(crate) struct RoutinesView {
    data: RuntimeProjectData,
    selection: ProjectSelection,
    state: RoutinesViewState,
    seat_names: HashMap<SeatId, String>,
    shell: gpui::WeakEntity<AppShell>,
    load_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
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
    routine_load_gate: Option<std::sync::Arc<(std::sync::atomic::AtomicBool, tokio::sync::Notify)>>,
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
    last_run: Option<hull_runtime::RoutineLastRun>,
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
        Some("A Run now request is already queued for this routine.")
    } else if command_busy {
        Some("Finish or retry the current routine change before running another.")
    } else {
        None
    }
}

fn command_submission_allowed(
    mutation_busy: bool,
    author_pending: bool,
    pending_command: Option<CommandId>,
    incoming_command: CommandId,
) -> bool {
    !mutation_busy
        && !author_pending
        && pending_command.is_none_or(|pending| pending == incoming_command)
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
    last_run: hull_runtime::RoutineLastRun,
    load: DeclaredResultLoad,
}

enum DeclaredResultLoad {
    Loading,
    Loaded(Result<Box<WorkSnapshot>, ProjectLoadError>),
}

#[derive(Debug, PartialEq, Eq)]
enum DeclaredResultValue {
    Text(String),
    NoDeclaration,
    DifferentSource,
    BindingMismatch,
}

const MAX_DECLARED_RESULT_CHARS: usize = 1_200;

fn declared_result_value(
    project: ProjectId,
    routine: RoutineId,
    last_run: hull_runtime::RoutineLastRun,
    snapshot_project: ProjectId,
    snapshot_task: TaskId,
    completion: Option<(&str, QueueItemId, RunId)>,
) -> DeclaredResultValue {
    if last_run.project != project
        || last_run.routine != routine
        || snapshot_project != project
        || snapshot_task != last_run.task
    {
        return DeclaredResultValue::BindingMismatch;
    }
    let Some((result, source_item, source_run)) = completion else {
        return DeclaredResultValue::NoDeclaration;
    };
    if source_item != last_run.obligation || source_run != last_run.run {
        return DeclaredResultValue::DifferentSource;
    }
    let mut chars = result.chars();
    let bounded = chars
        .by_ref()
        .take(MAX_DECLARED_RESULT_CHARS)
        .collect::<String>();
    DeclaredResultValue::Text(if chars.next().is_some() {
        format!("{bounded}…")
    } else {
        bounded
    })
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
}

#[derive(Clone)]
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
    hour: i8,
    minute: i8,
    weekly: bool,
}

impl PendingCommand {
    fn command_id(&self) -> CommandId {
        match self {
            Self::Pause(input) => input.command_id,
            Self::Delete(input) => input.command_id,
            Self::RunNow(input) => input.command_id,
            Self::Create(input) => input.command_id,
            Self::Edit(input) => input.command_id,
        }
    }
}

impl RoutinesView {
    fn commands_blocked(&self) -> bool {
        self.mutation_busy || self.pending_command.is_some() || self.pending_author.is_some()
    }

    fn can_submit_command(&self, command_id: CommandId) -> bool {
        command_submission_allowed(
            self.mutation_busy,
            self.pending_author.is_some(),
            self.pending_command
                .as_ref()
                .map(PendingCommand::command_id),
            command_id,
        )
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        seat_names: HashMap<SeatId, String>,
        shell: gpui::WeakEntity<AppShell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let outcome_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Name this routine"));
        let instruction_input =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work to run"));
        let time_input = cx.new(|cx| InputState::new(window, cx).placeholder("09:00"));
        let outcome_subscription = cx.subscribe(&outcome_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let instruction_subscription = cx.subscribe(&instruction_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let time_subscription = cx.subscribe(&time_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let view = Self {
            data,
            selection,
            state: RoutinesViewState::default(),
            seat_names,
            shell,
            load_task: None,
            preview_task: None,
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
        cx: &mut Context<Self>,
    ) {
        let changed = self.selection.project() != data.project();
        self.data = data;
        self.seat_names = seat_names;
        if changed {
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
