//! Project-scoped routines list. Runtime owns recurrence expansion and next-run truth.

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
use crate::shell::runtime_data::routines::RoutinesViewState;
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

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.declared_result = None;
        self.declared_result_task = None;
        self.load_routines(cx);
    }

    pub(crate) fn refresh_after_run_terminal_event(
        &mut self,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) {
        if self.selection.project() == project {
            self.load_routines(cx);
        }
    }

    fn retry_conflict_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(mut notice) = self.revision_conflict else {
            return;
        };
        notice.stage = RevisionConflictStage::Refreshing;
        self.revision_conflict = Some(notice);
        self.reload(cx);
    }

    fn review_conflict_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.conflict_draft.clone() {
            self.editing = Some(draft.editing);
            self.selected_target = draft.selected_target;
            self.weekly = draft.weekly;
            self.frequency_change = draft.frequency_change;
            self.outcome_input.update(cx, |input, cx| {
                input.set_value(draft.title, window, cx);
            });
            self.time_input.update(cx, |input, cx| {
                input.set_value(draft.time, window, cx);
            });
            self.instruction_input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
            self.edit_base_state = if self
                .revision_conflict
                .is_some_and(|notice| !notice.edit_rebased)
            {
                EditBaseState::Stale
            } else {
                EditBaseState::Current
            };
        }
        self.editor_open = true;
        self.focus_title_after_open = true;
        cx.notify();
    }

    fn dismiss_conflict_notice(&mut self, cx: &mut Context<Self>) {
        self.revision_conflict = None;
        self.conflict_draft = None;
        cx.notify();
    }

    fn conflict_draft_snapshot(&self, cx: &Context<Self>) -> Option<ConflictDraft> {
        self.editing.clone().map(|editing| ConflictDraft {
            editing,
            selected_target: self.selected_target,
            weekly: self.weekly,
            frequency_change: self.frequency_change,
            title: self.outcome_input.read(cx).value().to_string(),
            time: self.time_input.read(cx).value().to_string(),
        })
    }

    fn clear_resolved_conflict_draft(&mut self, edited_routine: Option<RoutineId>) {
        if edited_routine.is_some_and(|routine| {
            self.conflict_draft
                .as_ref()
                .is_some_and(|draft| draft.editing.id == routine)
        }) {
            self.conflict_draft = None;
            self.revision_conflict = None;
        }
    }

    fn refresh_after_revision_conflict(
        &mut self,
        edited_routine: Option<RoutineId>,
        conflict_draft: Option<ConflictDraft>,
        cx: &mut Context<Self>,
    ) {
        if let Some(conflict_draft) = conflict_draft {
            self.conflict_draft = Some(conflict_draft);
            self.revision_conflict = Some(RevisionConflictNotice {
                stage: RevisionConflictStage::Refreshing,
                edited_routine,
                edit_rebased: false,
            });
            self.edit_base_state = EditBaseState::Stale;
        } else if self.conflict_draft.is_none() {
            self.revision_conflict = Some(RevisionConflictNotice {
                stage: RevisionConflictStage::Refreshing,
                edited_routine,
                edit_rebased: false,
            });
        }
        self.reload(cx);
    }

    fn load_routines(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection;
        let request = CommandId::new();
        #[cfg(test)]
        let routine_load_gate = self.routine_load_gate.take();
        self.state.begin(selection, request);
        let data = self.data.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request).await;
            #[cfg(test)]
            if let Some(gate) = routine_load_gate {
                gate.0.store(true, std::sync::atomic::Ordering::Release);
                gate.1.notified().await;
            }
            let _ = this.update(cx, |view, cx| {
                if view.state.apply(outcome) {
                    view.load_task = None;
                    let selection = view.selection;
                    let last_runs = &view.state.last_runs;
                    view.accepted_runs.retain(|routine, accepted| {
                        accepted.selection == selection
                            && !last_runs
                                .get(routine)
                                .copied()
                                .flatten()
                                .is_some_and(|run| {
                                    run.routine == *routine && run.occurrence == accepted.occurrence
                                })
                    });
                    let draft_rebased = view.conflict_draft.as_mut().is_some_and(|draft| {
                        if let Some(current) = view
                            .state
                            .rows
                            .iter()
                            .find(|row| row.id == draft.editing.id)
                            .cloned()
                        {
                            reconcile_unmodified_frequency(
                                draft.frequency_change,
                                &mut draft.weekly,
                                &current.recurrence,
                            );
                            draft.editing = current;
                            true
                        } else {
                            false
                        }
                    });
                    if let Some(notice) = view.revision_conflict
                        && notice.stage == RevisionConflictStage::Refreshing
                    {
                        if view.state.error {
                            view.revision_conflict = Some(RevisionConflictNotice {
                                stage: RevisionConflictStage::RefreshFailed,
                                ..notice
                            });
                        } else {
                            let edit_rebased = notice.edited_routine.is_none() || draft_rebased;
                            view.revision_conflict = Some(RevisionConflictNotice {
                                stage: RevisionConflictStage::Refreshed,
                                edit_rebased,
                                ..notice
                            });
                        }
                    } else if let Some(notice) = view.revision_conflict
                        && notice.edited_routine.is_some()
                    {
                        view.revision_conflict = Some(RevisionConflictNotice {
                            edit_rebased: draft_rebased,
                            ..notice
                        });
                    }
                    view.load_missing_previews(cx);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn load_missing_previews(&mut self, cx: &mut Context<Self>) {
        if self.preview_task.is_some() {
            return;
        }
        let selection = self.selection;
        let data = self.data.clone();
        let routines = self
            .state
            .rows
            .iter()
            .filter(|routine| !self.state.previews.contains_key(&routine.id))
            .map(|routine| routine.id)
            .collect::<Vec<_>>();
        if routines.is_empty() {
            return;
        }

        self.preview_task = Some(cx.spawn(async move |this, cx| {
            for routine in routines {
                let request = CommandId::new();
                let accepted = this
                    .update(cx, |view, _| {
                        view.state.begin_preview(selection, routine, request)
                    })
                    .unwrap_or(false);
                if !accepted {
                    continue;
                }
                let outcome = data.load_routine_preview(selection, request, routine).await;
                let _ = this.update(cx, |view, cx| {
                    if view.state.apply_preview(outcome) {
                        cx.notify();
                    }
                });
            }
            let _ = this.update(cx, |view, cx| {
                view.preview_task = None;
                view.load_missing_previews(cx);
            });
        }));
    }

    fn retry_preview(&mut self, routine: RoutineId, cx: &mut Context<Self>) {
        let exists_and_enabled = self
            .state
            .rows
            .iter()
            .any(|row| row.id == routine && row.enabled);
        if !exists_and_enabled || !matches!(self.state.previews.get(&routine), Some(Err(_))) {
            return;
        }

        self.state.previews.remove(&routine);
        self.load_missing_previews(cx);
        cx.notify();
    }

    fn toggle_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: Option<hull_runtime::RoutineLastRun>,
        cx: &mut Context<Self>,
    ) {
        let Some(last_run) = last_run else {
            return;
        };
        if last_run.project != self.selection.project() || last_run.routine != routine {
            return;
        }
        let is_open = self.declared_result.as_ref().is_some_and(|detail| {
            detail.selection == self.selection
                && detail.routine == routine
                && detail.last_run == last_run
        });
        if is_open {
            self.declared_result = None;
            self.declared_result_task = None;
            cx.notify();
            return;
        }
        self.load_declared_result(routine, last_run, cx);
    }

    fn load_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: hull_runtime::RoutineLastRun,
        cx: &mut Context<Self>,
    ) {
        let selection = self.selection;
        self.declared_result = Some(DeclaredResultDetail {
            selection,
            routine,
            last_run,
            load: DeclaredResultLoad::Loading,
        });
        let data = self.data.clone();
        self.declared_result_task = Some(cx.spawn(async move |this, cx| {
            let result = data.work_snapshot(last_run.task).await;
            let _ = this.update(cx, |view, cx| {
                let Some(detail) = view.declared_result.as_mut() else {
                    return;
                };
                if detail.selection != selection
                    || detail.routine != routine
                    || detail.last_run != last_run
                {
                    return;
                }
                detail.load = DeclaredResultLoad::Loaded(result.map(Box::new));
                view.declared_result_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry_declared_result(
        &mut self,
        routine: RoutineId,
        last_run: hull_runtime::RoutineLastRun,
        cx: &mut Context<Self>,
    ) {
        if self.declared_result.as_ref().is_some_and(|detail| {
            detail.selection == self.selection
                && detail.routine == routine
                && detail.last_run == last_run
                && matches!(detail.load, DeclaredResultLoad::Loaded(Err(_)))
        }) {
            self.load_declared_result(routine, last_run, cx);
        }
    }

    fn pause_or_resume(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let input = SetRoutinePausedInput {
            command_id: CommandId::new(),
            routine: routine.id,
            expected_revision: routine.revision,
            paused_at: Timestamp::now(),
            paused: routine.enabled,
        };
        self.submit_command(PendingCommand::Pause(input), cx);
    }

    fn delete(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let input = DeleteRoutineInput {
            command_id: CommandId::new(),
            routine: routine.id,
            expected_revision: routine.revision,
            deleted_at: Timestamp::now(),
        };
        self.submit_command(PendingCommand::Delete(input), cx);
    }

    fn run_now(&mut self, routine: &RoutineDefinition, cx: &mut Context<Self>) {
        let last_run = self.state.last_runs.get(&routine.id).copied().flatten();
        let queued = accepted_run_is_queued(
            self.accepted_runs.get(&routine.id).copied(),
            self.selection,
            routine.id,
            last_run,
        );
        if run_now_blocked_reason(self.commands_blocked(), queued).is_some() {
            return;
        }

        let command_id = CommandId::new();
        let requested_at = Timestamp::now();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::RunNow {
                command: command_id,
            },
            routine: routine.id,
            routine_revision: routine.revision,
            timing: OccurrenceTiming::RunNow { requested_at },
            disposition: OccurrenceDisposition::Pending,
            task: Some(TaskId::new()),
            obligation: Some(QueueItemId::new()),
            wake: Some(WakeId::new()),
            run: None,
            created_at: requested_at,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        };
        self.submit_command(
            PendingCommand::RunNow(RunRoutineNowInput {
                command_id,
                routine: routine.id,
                expected_revision: routine.revision,
                requested_at,
                occurrence,
                title: routine.work.outcome.clone(),
            }),
            cx,
        );
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(routine) = self.confirm_delete.take() else {
            return;
        };
        self.delete(&routine, cx);
    }

    fn open_editor(
        &mut self,
        routine: Option<&RoutineDefinition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor_return = window.focused(cx).map(EditorReturnTarget::Focus);
        self.editing.clone_from(&routine.cloned());
        self.editor_error = None;
        self.weekly = routine
            .as_ref()
            .and_then(|item| frequency_for_recurrence(&item.recurrence));
        self.frequency_change = FrequencyChange::Unchanged;
        let target = routine
            .as_ref()
            .map(|item| item.target)
            .or_else(|| self.seat_names.keys().copied().min());
        self.selected_target = target;
        let title = routine
            .as_ref()
            .map_or_else(String::new, |item| item.work.outcome.clone());
        let time = routine
            .as_ref()
            .map_or_else(String::new, |item| recurrence_time(&item.recurrence));
        self.outcome_input
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.time_input
            .update(cx, |input, cx| input.set_value(time, window, cx));
        self.instruction_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.editor_open = true;
        self.edit_base_state = EditBaseState::Current;
        self.focus_title_after_open = true;
        self.editor_error = if target.is_none() {
            Some("Add a seat to this project before creating a routine.")
        } else {
            None
        };
        cx.notify();
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.conflict_draft.as_mut()
            && self
                .editing
                .as_ref()
                .is_some_and(|editing| editing.id == draft.editing.id)
        {
            draft.editing = self
                .editing
                .clone()
                .unwrap_or_else(|| draft.editing.clone());
            draft.selected_target = self.selected_target;
            draft.weekly = self.weekly;
            draft.frequency_change = self.frequency_change;
            draft.title = self.outcome_input.read(cx).value().to_string();
            draft.time = self.time_input.read(cx).value().to_string();
        }
        self.editor_open = false;
        self.editing = None;
        self.edit_base_state = EditBaseState::Current;
        self.editor_error = None;
        if let Some(EditorReturnTarget::Focus(focus)) = self.editor_return.take() {
            cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
        }
        cx.notify();
    }

    fn handle_editor_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_open {
            return;
        }
        let key = editor_key_action(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.shift,
            event.keystroke.modifiers.control
                || event.keystroke.modifiers.alt
                || event.keystroke.modifiers.platform
                || event.keystroke.modifiers.function,
        );
        if key == EditorKeyAction::Close {
            self.close_editor(window, cx);
            window.prevent_default();
            cx.stop_propagation();
        } else if matches!(key, EditorKeyAction::Next | EditorKeyAction::Previous) {
            self.move_editor_focus(key == EditorKeyAction::Previous, window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn move_editor_focus(&mut self, previous: bool, window: &mut Window, cx: &mut Context<Self>) {
        let first_stop = self.outcome_input.read(cx).focus_handle(cx);
        crate::focus_trap::cycle_focus_within(
            &self.editor_focus,
            &first_stop,
            previous,
            window,
            cx,
        );
    }

    fn cycle_target(&mut self, cx: &mut Context<Self>) {
        let mut targets = self.seat_names.keys().copied().collect::<Vec<_>>();
        targets.sort();
        if targets.is_empty() {
            return;
        }
        let next = self
            .selected_target
            .and_then(|target| targets.iter().position(|id| *id == target))
            .map_or(0, |index| (index + 1) % targets.len());
        self.selected_target = targets.get(next).copied();
        cx.notify();
    }

    fn toggle_weekly(&mut self, cx: &mut Context<Self>) {
        self.weekly = Some(!self.weekly.unwrap_or(true));
        self.frequency_change = FrequencyChange::UserSelected;
        cx.notify();
    }

    fn build_editor_recurrence(&self, hour: i8, minute: i8) -> Result<Recurrence, &'static str> {
        match (self.weekly, self.editing.as_ref()) {
            (Some(weekly), Some(original)) => match &original.recurrence {
                Recurrence::OneOff { .. } => make_recurrence(weekly, hour, minute)
                    .map_err(|()| "The local time zone is unavailable. Try again later."),
                recurrence => edited_recurring_recurrence(
                    recurrence,
                    weekly,
                    self.frequency_change == FrequencyChange::UserSelected,
                    hour,
                    minute,
                )
                .ok_or("Choose Daily or Weekdays to change this routine's schedule."),
            },
            (Some(weekly), None) => make_recurrence(weekly, hour, minute)
                .map_err(|()| "The local time zone is unavailable. Try again later."),
            (None, Some(original)) => unchanged_one_off(&original.recurrence, hour, minute)
                .ok_or("Choose Daily or Weekdays to change this one-off time."),
            (None, None) => Err("Choose a recurrence before saving this routine."),
        }
    }

    fn editor_recurrence(
        &mut self,
        hour: i8,
        minute: i8,
        cx: &mut Context<Self>,
    ) -> Option<Recurrence> {
        self.build_editor_recurrence(hour, minute)
            .map_err(|message| {
                self.editor_error = Some(message);
                cx.notify();
            })
            .ok()
    }

    fn begin_save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.commands_blocked() {
            return;
        }
        if self.conflict_draft.as_ref().is_some_and(|draft| {
            self.editing.as_ref().map(|editing| editing.id) != Some(draft.editing.id)
        }) {
            self.editor_error =
                Some("Review or discard the preserved draft before saving another routine.");
            cx.notify();
            return;
        }
        if self.edit_base_state == EditBaseState::Stale {
            self.editor_error = Some(
                "The current routine version is not visible yet. Close this draft and locate the current routine before saving.",
            );
            cx.notify();
            return;
        }
        let title = self.outcome_input.read(cx).value().to_string();
        let time_text = self.time_input.read(cx).value().to_string();
        let Some(target) = self.selected_target else {
            self.editor_error = Some("Add a seat to this project before creating a routine.");
            cx.notify();
            return;
        };
        let Some((hour, minute)) = parse_clock(&time_text) else {
            self.editor_error = Some("Enter a valid local time, such as 09:00.");
            cx.notify();
            return;
        };
        if title.trim().is_empty() {
            self.editor_error = Some("Add a name for this routine.");
            cx.notify();
            return;
        }
        let Some(recurrence) = self.editor_recurrence(hour, minute, cx) else {
            return;
        };
        if let Some(original) = self.editing.clone() {
            self.save_edit(&original, target, title.trim(), recurrence, cx);
        } else {
            let instruction = self.instruction_input.read(cx).value().to_string();
            if instruction.trim().is_empty() {
                self.editor_error = Some("Describe the work this routine should run.");
                cx.notify();
                return;
            }
            let author = PendingAuthor {
                selection: self.selection,
                request: CommandId::new(),
                instruction,
                target,
                title: title.trim().to_owned(),
                hour,
                minute,
                weekly: self.weekly.unwrap_or(false),
            };
            self.pending_author = Some(author.clone());
            self.author_new_routine(author, cx);
        }
    }

    fn save_edit(
        &mut self,
        original: &RoutineDefinition,
        target: SeatId,
        title: &str,
        recurrence: Recurrence,
        cx: &mut Context<Self>,
    ) {
        let Some(revision) = original.revision.next() else {
            self.editor_error = Some("This routine has reached its revision limit.");
            cx.notify();
            return;
        };
        let mut definition = (*original).clone();
        definition.revision = revision;
        definition.target = target;
        title.clone_into(&mut definition.work.outcome);
        definition.recurrence = recurrence;
        definition.next_due = None;
        let input = EditRoutineInput {
            command_id: CommandId::new(),
            routine: original.id,
            expected_revision: original.revision,
            scheduled_at: Timestamp::now(),
            definition,
        };
        self.editor_open = false;
        self.submit_command(PendingCommand::Edit(input), cx);
    }

    fn author_new_routine(&mut self, author: PendingAuthor, cx: &mut Context<Self>) {
        let selection = author.selection;
        let data = self.data.clone();
        let project = self.data.project();
        self.mutation_busy = true;
        self.editor_error = None;
        self.editor_open = false;
        cx.spawn(async move |this, cx| {
            let artifact = data
                .author_routine_input(selection, author.request, author.instruction.clone())
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.selection != selection {
                    return;
                }
                if artifact.selection != selection || artifact.request != author.request {
                    return;
                }
                let Ok(pins) = artifact.result else {
                    view.mutation_busy = false;
                    view.mutation_error =
                        Some("Couldn't save the routine input. Retry the same request.");
                    cx.notify();
                    return;
                };
                let Ok(recurrence) = make_recurrence(author.weekly, author.hour, author.minute)
                else {
                    view.mutation_busy = false;
                    view.mutation_error = Some("Routine time zone is unavailable.");
                    cx.notify();
                    return;
                };
                let Ok(scope) = Scope::new(project, None, None) else {
                    view.mutation_busy = false;
                    view.mutation_error = Some("Couldn't prepare the routine. Try again.");
                    cx.notify();
                    return;
                };
                let definition = RoutineDefinition {
                    id: RoutineId::new(),
                    revision: RoutineRevision::FIRST,
                    scope,
                    target: author.target,
                    work: PinnedRoutineWork {
                        outcome: author.title,
                        done_condition: "The requested work is complete.".to_owned(),
                        payload: pins.payload,
                        source_revision: pins.source_revision,
                    },
                    recurrence,
                    enabled: true,
                    missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                    paused_ranges: Vec::new(),
                    next_due: None,
                };
                let input = CreateRoutineInput {
                    command_id: CommandId::new(),
                    scheduled_at: Timestamp::now(),
                    definition,
                };
                view.pending_author = None;
                view.mutation_busy = false;
                view.submit_command(PendingCommand::Create(input), cx);
            });
        })
        .detach();
    }

    fn retry_command(&mut self, cx: &mut Context<Self>) {
        if let Some(command) = self.pending_command.clone() {
            self.submit_command(command, cx);
        } else if let Some(author) = self.pending_author.clone() {
            self.author_new_routine(author, cx);
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Keeps command dispatch and matching completion handling together."
    )]
    fn submit_command(&mut self, command: PendingCommand, cx: &mut Context<Self>) {
        if !self.can_submit_command(command.command_id()) {
            return;
        }

        let edited_routine = match &command {
            PendingCommand::Edit(input) => Some(input.routine),
            _ => None,
        };
        let conflict_draft = edited_routine.and_then(|_| self.conflict_draft_snapshot(cx));
        self.pending_command = Some(command.clone());
        self.mutation_busy = true;
        self.mutation_error = None;
        if self.conflict_draft.is_none() {
            self.revision_conflict = None;
        }
        self.edit_base_state = EditBaseState::Current;
        let selection = self.selection;
        let accepted_run = match &command {
            PendingCommand::RunNow(input) => Some(AcceptedRoutineRun {
                selection,
                routine: input.routine,
                occurrence: input.occurrence.id,
            }),
            _ => None,
        };
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let (outcome_selection, command_id, result) = match command {
                PendingCommand::Pause(input) => {
                    let outcome = data.set_routine_paused(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::Delete(input) => {
                    let outcome = data.delete_routine(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::RunNow(input) => {
                    let outcome = data.run_routine_now(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::Create(input) => {
                    let outcome = data.create_routine(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
                PendingCommand::Edit(input) => {
                    let outcome = data.edit_routine(selection, input).await;
                    (
                        outcome.selection,
                        outcome.command_id,
                        outcome.result.map(|_| ()),
                    )
                }
            };
            let _ = this.update(cx, move |view, cx| {
                let matches_pending = view
                    .pending_command
                    .as_ref()
                    .is_some_and(|pending| pending.command_id() == command_id);
                if view.selection != outcome_selection || !matches_pending {
                    return;
                }
                view.mutation_busy = false;
                match result {
                    Ok(()) => {
                        view.pending_command = None;
                        if let Some(accepted_run) = accepted_run {
                            view.accepted_runs
                                .insert(accepted_run.routine, accepted_run);
                        }
                        view.clear_resolved_conflict_draft(edited_routine);
                        view.reload(cx);
                    }
                    Err(error) if is_routine_revision_conflict(&error) => {
                        view.pending_command = None;
                        view.refresh_after_revision_conflict(edited_routine, conflict_draft, cx);
                    }
                    Err(_) => {
                        view.mutation_error =
                            Some("Routine change failed. Retry the same command.");
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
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
