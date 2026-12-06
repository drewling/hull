//! Project-scoped routines list. Runtime owns recurrence expansion and next-run truth.

mod commands;
mod editor;
mod loading;
mod paging;
mod presentation;

use crate::dialogs::WindowDialogExt as _;
use presentation::{
    EditorKeyAction, editor_key_action, one_off_schedule, parse_clock, recurrence_time,
    recurring_schedule,
};
use std::{collections::HashMap, rc::Rc};

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable, IconName,
    calendar::Date,
    date_picker::{DatePicker, DatePickerState},
    h_flex,
    input::{Input, InputEvent, InputGroup, InputState, Textarea, TextareaState},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use hull_core::{
    CommandId, MissedRunPolicy, NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition,
    OccurrenceId, OccurrenceKey, OccurrenceTiming, PinnedRoutineWork, ProjectId, Recurrence,
    RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, TaskId, Timestamp, ValidatedZone,
    WakeId,
};
use hull_core::{CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, SetRoutinePausedInput};

use crate::components::{empty_state, error_state, loading_status};
use crate::runtime_data::routines::{RoutinePagingState, RoutinesViewState};
use crate::runtime_data::{ProjectCommandError, ProjectSelection, RuntimeProjectData};
use crate::theme::{BODY_SIZE, META_SIZE, spacing};

const ROUTINES_MAX_WIDTH: f32 = 1120.;
const ROUTINES_EDITOR_MAX_WIDTH: f32 = 520.;
const INVALID_TIME_MESSAGE: &str = "Enter a valid local time, such as 09:00.";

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
    paging_visible: bool,
    list_scroll: gpui::ScrollHandle,
    list_focus: FocusHandle,
    selection: ProjectSelection,
    state: RoutinesViewState,
    seat_names: HashMap<SeatId, (String, Option<String>)>,
    roster_availability: crate::view_model::RosterAvailability,
    load_task: Option<Task<()>>,
    instruction_load_task: Option<Task<()>>,
    instruction_failure: Option<Rc<()>>,
    instruction_loaded: bool,
    instruction_editable: bool,
    declared_result: Option<DeclaredResultDetail>,
    declared_result_focus: FocusHandle,
    declared_result_task: Option<Task<()>>,
    pending_command: Option<PendingCommand>,
    accepted_runs: HashMap<RoutineId, AcceptedRoutineRun>,
    pending_author: Option<PendingAuthor>,
    mutation_busy: bool,
    mutation_error: Option<Rc<str>>,
    save_failure: Option<Rc<()>>,
    stale_save_failure: Option<Rc<()>>,
    revision_conflict: Option<RevisionConflictNotice>,
    conflict_draft: Option<ConflictDraft>,
    edit_base_state: EditBaseState,
    editor_open: bool,
    editor_dialog: Option<(Option<FocusHandle>, Rc<()>)>,
    focus_title_after_open: bool,
    editor_focus: FocusHandle,
    editor_scroll: gpui::ScrollHandle,
    schedule_focus: FocusHandle,
    schedule_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    date_was_focused: std::rc::Rc<std::cell::Cell<bool>>,
    editor_return: Option<EditorReturnTarget>,
    editing: Option<RoutineDefinition>,
    create_enabled: bool,
    create_enabled_focus: FocusHandle,
    create_enabled_was_focused: Rc<std::cell::Cell<bool>>,
    confirm_delete: Option<RoutineDefinition>,
    delete_dialog: Option<(Option<FocusHandle>, Rc<()>)>,
    editor_error: Option<&'static str>,
    time_edited: bool,
    time_error_visible: bool,
    outcome_input: Entity<InputState>,
    instruction_input: Entity<TextareaState>,
    time_input: Entity<InputState>,
    date_picker: Entity<DatePickerState>,
    _date_subscription: Subscription,
    _outcome_subscription: Subscription,
    _instruction_subscription: Subscription,
    _time_subscription: Subscription,
    selected_target: Option<SeatId>,
    frequency: Frequency,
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
    Loaded(Result<DeclaredResultPages, Rc<DeclaredResultPageError>>),
}

struct DeclaredResultPages {
    value: DeclaredResultValue,
    outcome_revision: Option<u64>,
    total_text_bytes: u64,
    next_cursor: Option<hull_core::WorkOutcomeCursor>,
    evidence: Vec<hull_core::ArtifactRef>,
    total_evidence: u64,
    loading_more: bool,
    error: Option<Rc<DeclaredResultPageError>>,
}

#[derive(Debug, Eq, PartialEq)]
enum DeclaredResultAction {
    RetryFirstPage,
    LoadNext(hull_core::WorkOutcomeCursor),
    RetryNext(hull_core::WorkOutcomeCursor),
    Reload,
}

impl DeclaredResultPages {
    fn action(&self) -> Option<DeclaredResultAction> {
        if self.loading_more {
            return None;
        }
        match self.error.as_deref() {
            Some(DeclaredResultPageError::Changed) => Some(DeclaredResultAction::Reload),
            Some(DeclaredResultPageError::Request) => self
                .next_cursor
                .clone()
                .map(DeclaredResultAction::RetryNext),
            None => self.next_cursor.clone().map(DeclaredResultAction::LoadNext),
        }
    }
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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Frequency {
    #[default]
    Once,
    Daily,
    Weekdays,
    Weekly(jiff::civil::Weekday),
    Monthly(u8),
}

impl Frequency {
    fn label(self) -> &'static str {
        match self {
            Self::Once => "Once",
            Self::Daily => "Daily",
            Self::Weekdays => "Weekdays",
            Self::Weekly(_) => "Weekly",
            Self::Monthly(_) => "Monthly",
        }
    }
}

fn frequency_for_recurrence(recurrence: &Recurrence) -> Frequency {
    match recurrence {
        Recurrence::Weekly { weekdays, .. }
            if weekdays
                == &[
                    jiff::civil::Weekday::Monday,
                    jiff::civil::Weekday::Tuesday,
                    jiff::civil::Weekday::Wednesday,
                    jiff::civil::Weekday::Thursday,
                    jiff::civil::Weekday::Friday,
                ] =>
        {
            Frequency::Weekdays
        }
        Recurrence::Weekly { weekdays, .. } => Frequency::Weekly(
            weekdays
                .first()
                .copied()
                .unwrap_or(jiff::civil::Weekday::Monday),
        ),
        Recurrence::Daily { .. } => Frequency::Daily,
        Recurrence::Monthly { day_of_month, .. } => Frequency::Monthly(*day_of_month),
        Recurrence::OneOff { .. } => Frequency::Once,
    }
}

fn recurrence_date(recurrence: &Recurrence) -> Date {
    let Recurrence::OneOff { at } = recurrence else {
        return Date::Single(None);
    };
    Date::Single(
        at.as_utc()
            .to_zoned(jiff::tz::TimeZone::system())
            .date()
            .to_string()
            .parse()
            .ok(),
    )
}

fn reconcile_unmodified_schedule(draft: &mut ConflictDraft, recurrence: &Recurrence) {
    let date_changed = draft.frequency == Frequency::Once
        && draft.date != recurrence_date(&draft.editing.recurrence);
    if date_changed {
        draft.frequency_change = FrequencyChange::UserSelected;
    } else if draft.frequency_change == FrequencyChange::Unchanged {
        draft.frequency = frequency_for_recurrence(recurrence);
        draft.date = recurrence_date(recurrence);
    }
    if draft.time == recurrence_time(&draft.editing.recurrence) {
        draft.time = recurrence_time(recurrence);
    }
}

#[derive(Clone)]
struct ConflictDraft {
    editing: RoutineDefinition,
    selected_target: Option<SeatId>,
    frequency: Frequency,
    frequency_change: FrequencyChange,
    title: String,
    time: String,
    date: Date,
    instruction: String,
    instruction_editable: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum PendingCommand {
    Pause(SetRoutinePausedInput),
    Delete(DeleteRoutineInput),
    RunNow(Occurrence),
    Create(CreateRoutineInput),
    Edit(EditRoutineInput),
}

#[derive(Clone)]
struct PendingAuthor {
    editor_intent: Option<Rc<()>>,
    selection: ProjectSelection,
    request: CommandId,
    instruction: String,
    target: SeatId,
    title: String,
    recurrence: Recurrence,
    editing: Option<RoutineDefinition>,
    enabled: bool,
}

impl RoutinesView {
    pub(crate) fn set_roster(
        &mut self,
        project: ProjectId,
        roster: &crate::view_model::SeatRoster,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() != project {
            return;
        }
        self.roster_availability = roster.availability;
        if roster.availability == crate::view_model::RosterAvailability::Available {
            self.seat_names = roster
                .seats
                .iter()
                .map(|seat| (seat.seat, (seat.display_name.clone(), seat.icon.clone())))
                .collect();
        }
        cx.notify();
    }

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
        !self.mutation_busy
            && (self.pending_author.is_none()
                || matches!(command, PendingCommand::Create(_) | PendingCommand::Edit(_)))
            && self
                .pending_command
                .as_ref()
                .is_none_or(|pending| pending == command)
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        seat_names: HashMap<SeatId, (String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let outcome_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Name this routine"));
        let instruction_input =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the work to run"));
        let time_input = cx.new(|cx| InputState::new(window, cx).placeholder("09:00"));
        let date_picker = cx.new(|cx| DatePickerState::new(window, cx));
        let date_subscription = cx.subscribe_in(&date_picker, window, |view, _, _, window, cx| {
            view.discard_failed_save(window, cx);
            cx.notify();
        });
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
        let time_subscription = cx.subscribe_in(
            &time_input,
            window,
            |view, input, event, window, cx| match event {
                InputEvent::Change => {
                    if view.editor_open && input.read(cx).focus_handle(cx).is_focused(window) {
                        view.time_edited = true;
                    }
                    if parse_clock(&input.read(cx).value()).is_some() {
                        view.time_error_visible = false;
                    }
                    view.discard_failed_save(window, cx);
                    cx.notify();
                }
                InputEvent::Blur if view.editor_open && view.time_edited => {
                    view.time_error_visible = parse_clock(&input.read(cx).value()).is_none();
                    cx.notify();
                }
                _ => {}
            },
        );
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let roster_availability = if seat_names.is_empty() {
            crate::view_model::RosterAvailability::Loading
        } else {
            crate::view_model::RosterAvailability::Available
        };
        let view = Self {
            data,
            window_handle: window.window_handle(),
            paging_visible: true,
            list_scroll: gpui::ScrollHandle::new(),
            list_focus: cx.focus_handle().tab_stop(true),
            selection,
            state: RoutinesViewState::default(),
            seat_names,
            roster_availability,
            load_task: None,
            instruction_load_task: None,
            instruction_failure: None,
            instruction_loaded: true,
            instruction_editable: true,
            declared_result: None,
            declared_result_focus: cx.focus_handle(),
            declared_result_task: None,
            pending_command: None,
            accepted_runs: HashMap::new(),
            pending_author: None,
            mutation_busy: false,
            mutation_error: None,
            save_failure: None,
            stale_save_failure: None,
            revision_conflict: None,
            conflict_draft: None,
            edit_base_state: EditBaseState::Current,
            editor_open: false,
            editor_dialog: None,
            focus_title_after_open: false,
            editor_focus: cx.focus_handle(),
            editor_scroll: gpui::ScrollHandle::new(),
            schedule_focus: cx.focus_handle(),
            schedule_was_focused: std::rc::Rc::default(),
            date_was_focused: std::rc::Rc::default(),
            editor_return: None,
            editing: None,
            create_enabled: true,
            create_enabled_focus: cx.focus_handle(),
            create_enabled_was_focused: Rc::new(std::cell::Cell::new(false)),
            confirm_delete: None,
            delete_dialog: None,
            editor_error: None,
            time_edited: false,
            time_error_visible: false,
            outcome_input,
            instruction_input,
            time_input,
            date_picker,
            _date_subscription: date_subscription,
            _outcome_subscription: outcome_subscription,
            _instruction_subscription: instruction_subscription,
            _time_subscription: time_subscription,
            selected_target: None,
            frequency: Frequency::Once,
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
        seat_names: Option<HashMap<SeatId, (String, Option<String>)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.selection.project() != data.project();
        self.data = data;
        if changed {
            self.seat_names = seat_names.unwrap_or_default();
        } else if let Some(seat_names) = seat_names {
            self.seat_names = seat_names;
        }
        if changed {
            self.roster_availability = crate::view_model::RosterAvailability::Loading;
            use crate::toast_stack::ToastWindowExt as _;
            window.remove_toast::<Self>(cx);
            window.remove_toast1::<Self>(paging::TOAST_ID, cx);
            self.editor_open = false;
            if let Some((Some(owner), _)) = self.editor_dialog.take() {
                use gpui_component::WindowExt as _;
                window.close_owned_dialog(&owner, cx);
            }
            self.editing = None;
            self.instruction_load_task = None;
            self.instruction_failure = None;
            self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
            self.list_scroll = gpui::ScrollHandle::new();
            self.state = RoutinesViewState::default();
            self.pending_command = None;
            self.accepted_runs.clear();
            self.pending_author = None;
            self.confirm_delete = None;
            if let Some((Some(owner), _)) = self.delete_dialog.take() {
                use gpui_component::WindowExt as _;
                window.close_owned_dialog(&owner, cx);
            }
            self.mutation_busy = false;
            self.mutation_error = None;
            self.save_failure = None;
            self.stale_save_failure = None;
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
