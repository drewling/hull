//! Project-scoped routines list. Runtime owns recurrence expansion and next-run truth.

mod presentation;

use presentation::{
    EditorKeyAction, edited_recurring_recurrence, editor_key_action, make_recurrence, parse_clock,
    recurrence_time, unchanged_one_off,
};
#[cfg(test)]
use presentation::{
    append_zone_label, last_run_display, next_run_fallback_label, short_zone_label, weekday_label,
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
#[cfg(debug_assertions)]
use hull_core::{
    ArtifactRef, ContentHash, IANA_TZDATA_REVISION, NextDue, ProjectRelativePath, SourceRevision,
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
#[cfg(debug_assertions)]
use hull_runtime::{RoutineListItem, RoutineListPage};
use hull_runtime::{RoutineNextRunPreview, WorkSnapshot};

use crate::components::{empty_state, error_state, loading_state};
use crate::shell::runtime_data::ProjectLoadError;
#[cfg(debug_assertions)]
use crate::shell::runtime_data::routines::RoutinePageLoadOutcome;
use crate::shell::runtime_data::routines::RoutinesViewState;
use crate::shell::runtime_data::{ProjectCommandError, ProjectSelection, RuntimeProjectData};
use crate::{
    shell::AppShell,
    theme::{
        BODY_SIZE, DIALOG_WIDTH, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE,
        ROUTINE_NEXT_RUN_WIDTH, ROUTINE_SEAT_MAX_WIDTH, STATUS_DOT_SIZE, SURFACE_RADIUS,
        TITLE_SIZE, Theme, spacing,
    },
};

const ROUTINES_MAX_WIDTH: f32 = 1120.;

pub(crate) fn is_routine_revision_conflict(error: &ProjectCommandError) -> bool {
    matches!(error, ProjectCommandError::Runtime(error) if error.is_revision_conflict())
}

pub(crate) fn editor_tab_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("tab", gpui::NoAction, Some("RoutineEditor > Input")),
        gpui::KeyBinding::new("shift-tab", gpui::NoAction, Some("RoutineEditor > Input")),
    ]
}

// Debug-only fixtures for deterministic Routines review captures.
#[cfg(debug_assertions)]
fn routines_capture_fixture() -> Option<RoutinesCaptureFixture> {
    match std::env::var("HULL_ROUTINES_CAPTURE").as_deref() {
        Ok("error") => Some(RoutinesCaptureFixture::LoadError),
        Ok("last-runs") => Some(RoutinesCaptureFixture::LastRuns),
        Ok("later-page-failure") => Some(RoutinesCaptureFixture::LaterPageFailure),
        Ok("preview-error") => Some(RoutinesCaptureFixture::PreviewError),
        Ok("prefilled-editor") => Some(RoutinesCaptureFixture::PrefilledEditor),
        Ok("custom-weekly-editor") => Some(RoutinesCaptureFixture::CustomWeeklyEditor),
        Ok("refreshed-conflict") => Some(RoutinesCaptureFixture::RefreshedConflict),
        _ => None,
    }
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy)]
enum RoutinesCaptureFixture {
    LoadError,
    LastRuns,
    LaterPageFailure,
    PreviewError,
    PrefilledEditor,
    CustomWeeklyEditor,
    RefreshedConflict,
}

#[cfg(debug_assertions)]
fn last_runs_capture_next_due(routine: RoutineId) -> Option<NextDue> {
    let resolved_at = chrono::DateTime::parse_from_rfc3339("2026-10-26T16:00:00Z")
        .ok()
        .map(|timestamp| Timestamp::from_utc(timestamp.with_timezone(&chrono::Utc)))?;
    Some(NextDue {
        nominal: NominalScheduledOccurrenceKey::Recurring {
            routine,
            revision: RoutineRevision::FIRST,
            local: jiff::civil::date(2026, 10, 26).at(9, 0, 0, 0),
            zone_name: "America/Los_Angeles".to_owned(),
            tzdata_revision: IANA_TZDATA_REVISION.to_owned(),
        },
        resolved_at: Some(resolved_at),
    })
}

#[cfg(debug_assertions)]
fn captured_last_run(
    project: ProjectId,
    routine: RoutineId,
    state: hull_runtime::RoutineLastRunState,
    at: Timestamp,
) -> hull_runtime::RoutineLastRun {
    hull_runtime::RoutineLastRun {
        project,
        routine,
        occurrence: OccurrenceId::new(),
        task: TaskId::new(),
        obligation: QueueItemId::new(),
        run: RunId::new(),
        state,
        at,
    }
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
    #[cfg(debug_assertions)]
    capture_fixture: Option<RoutinesCaptureFixture>,
    #[cfg(test)]
    page_load_gate: Option<std::sync::Arc<(std::sync::atomic::AtomicBool, tokio::sync::Notify)>>,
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
        #[cfg(debug_assertions)]
        let capture_fixture = routines_capture_fixture();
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
            #[cfg(debug_assertions)]
            capture_fixture,
            #[cfg(test)]
            page_load_gate: None,
        };
        #[cfg(debug_assertions)]
        let view = Self::apply_capture_fixture(view, capture_fixture, window, cx);
        #[cfg(not(debug_assertions))]
        let view = {
            let mut view = view;
            view.reload(cx);
            view
        };
        view
    }

    #[cfg(debug_assertions)]
    fn apply_capture_fixture(
        mut view: Self,
        fixture: Option<RoutinesCaptureFixture>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        match fixture {
            Some(RoutinesCaptureFixture::LoadError) => view.state.error = true,
            Some(RoutinesCaptureFixture::LastRuns) => {
                if !view.load_last_runs_capture() {
                    view.state.error = true;
                }
            }
            Some(RoutinesCaptureFixture::LaterPageFailure) => {
                if !view.load_later_page_failure_capture() {
                    view.state.error = true;
                }
            }
            Some(RoutinesCaptureFixture::PreviewError) => {
                if !view.load_preview_error_capture() {
                    view.state.error = true;
                }
            }
            Some(RoutinesCaptureFixture::PrefilledEditor) => {
                let target = view
                    .seat_names
                    .keys()
                    .copied()
                    .min()
                    .unwrap_or_else(SeatId::new);
                view.seat_names
                    .entry(target)
                    .or_insert_with(|| "Builder".to_owned());
                view.open_new_routine(
                    target,
                    "Review the latest customer feedback".to_owned(),
                    window,
                    cx,
                );
            }
            Some(RoutinesCaptureFixture::CustomWeeklyEditor) => {
                if !view.load_custom_weekly_editor_capture(window, cx) {
                    view.state.error = true;
                }
            }
            Some(RoutinesCaptureFixture::RefreshedConflict) => {
                view.load_refreshed_conflict_capture();
            }
            None => view.reload(cx),
        }
        view
    }

    #[cfg(debug_assertions)]
    fn load_later_page_failure_capture(&mut self) -> bool {
        if !self.load_last_runs_capture() {
            return false;
        }
        let previews = std::mem::take(&mut self.state.previews);
        let rows = std::mem::take(&mut self.state.rows);
        let last_runs = std::mem::take(&mut self.state.last_runs);
        let selection = self.selection;
        let first_request = CommandId::new();
        self.state.begin(selection, first_request);
        let first_page = RoutinePageLoadOutcome {
            selection,
            request: first_request,
            offset: 0,
            result: Ok(RoutineListPage {
                routines: rows
                    .iter()
                    .cloned()
                    .map(|definition| RoutineListItem {
                        last_run: last_runs.get(&definition.id).copied().flatten(),
                        definition,
                        deleted_at: None,
                    })
                    .collect(),
                next_offset: Some(rows.len()),
            }),
        };
        if !self.state.apply(first_page) {
            return false;
        }
        self.state.previews = previews;
        let offset = self.state.next_offset.unwrap_or_default();
        let failed_request = CommandId::new();
        self.state.begin_page(selection, failed_request, offset);
        let failure = RoutinePageLoadOutcome {
            selection,
            request: failed_request,
            offset,
            result: Err(ProjectLoadError::from(
                hull_runtime::RuntimeError::ShuttingDown,
            )),
        };
        self.state.apply(failure)
    }

    #[cfg(debug_assertions)]
    fn load_preview_error_capture(&mut self) -> bool {
        if !self.load_last_runs_capture() {
            return false;
        }
        let Some(routine) = self.state.rows.get(1) else {
            return false;
        };
        self.state
            .previews
            .insert(routine.id, Err(ProjectLoadError::Busy));
        true
    }

    #[cfg(debug_assertions)]
    fn retry_later_page_capture(&mut self, offset: usize, cx: &mut Context<Self>) {
        if !self.state.error || self.state.next_offset != Some(offset) {
            return;
        }
        let Some(first) = self.state.rows.first().cloned() else {
            return;
        };
        let mut second = first.clone();
        second.id = RoutineId::new();
        "Confirm the follow-up review".clone_into(&mut second.work.outcome);
        let second_id = second.id;
        let selection = self.selection;
        let request = CommandId::new();
        self.state.begin_page(selection, request, offset);
        let outcome = RoutinePageLoadOutcome {
            selection,
            request,
            offset,
            result: Ok(RoutineListPage {
                routines: vec![
                    RoutineListItem {
                        definition: first,
                        deleted_at: None,
                        last_run: None,
                    },
                    RoutineListItem {
                        definition: second,
                        deleted_at: None,
                        last_run: None,
                    },
                ],
                next_offset: None,
            }),
        };
        if self.state.apply(outcome) {
            self.state
                .previews
                .insert(second_id, Ok(RoutineNextRunPreview::Unavailable));
            cx.notify();
        }
    }

    #[cfg(debug_assertions)]
    fn load_refreshed_conflict_capture(&mut self) {
        if !self.load_last_runs_capture() {
            self.state.error = true;
        }
        let draft = self.state.rows.first().cloned();
        if let Some(routine) = draft.as_ref() {
            self.editing = Some(routine.clone());
            self.selected_target = Some(routine.target);
            self.weekly = match &routine.recurrence {
                Recurrence::Daily { .. } => Some(false),
                Recurrence::Weekly { .. } => Some(true),
                Recurrence::OneOff { .. } => None,
            };
            self.frequency_change = FrequencyChange::Unchanged;
            self.conflict_draft = Some(ConflictDraft {
                editing: routine.clone(),
                selected_target: Some(routine.target),
                weekly: self.weekly,
                frequency_change: self.frequency_change,
                title: format!("{} (draft)", routine.work.outcome),
                time: recurrence_time(&routine.recurrence),
            });
        }
        self.revision_conflict = Some(RevisionConflictNotice {
            stage: RevisionConflictStage::Refreshed,
            edited_routine: draft.map(|routine| routine.id),
            edit_rebased: true,
        });
    }

    #[cfg(debug_assertions)]
    fn load_last_runs_capture(&mut self) -> bool {
        let Some(zone) = ValidatedZone::parse("America/Los_Angeles").ok() else {
            return false;
        };
        let project = self.data.project();
        let mut rows = Vec::new();
        let now = Timestamp::now();
        for (index, (name, seat_name, last_run)) in [
            (
                "Review overnight support tickets",
                "Builder",
                Some(hull_runtime::RoutineLastRunState::Ok),
            ),
            (
                "Summarize customer feedback",
                "Reviewer",
                Some(hull_runtime::RoutineLastRunState::Failed),
            ),
            (
                "Check new product signals",
                "Research and competitive customer signals",
                None,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let seat = self
                .seat_names
                .iter()
                .find_map(|(id, existing_name)| (existing_name == seat_name).then_some(*id))
                .unwrap_or_else(SeatId::new);
            self.seat_names
                .entry(seat)
                .or_insert_with(|| seat_name.to_owned());
            let id = RoutineId::new();
            let next_due = if index == 0 {
                last_runs_capture_next_due(id)
            } else {
                None
            };
            let Some(scope) = Scope::new(project, None, None).ok() else {
                return false;
            };
            let Some(payload_path) =
                ProjectRelativePath::new(".hull/work-inputs/capture.json").ok()
            else {
                return false;
            };
            let Some(source_path) = ProjectRelativePath::new("plans/capture.md").ok() else {
                return false;
            };
            rows.push(RoutineDefinition {
                id,
                revision: RoutineRevision::FIRST,
                scope,
                target: seat,
                work: PinnedRoutineWork {
                    outcome: name.to_owned(),
                    done_condition: "The review is recorded".to_owned(),
                    payload: ArtifactRef {
                        path: payload_path,
                        content_hash: ContentHash::sha256(b"capture work input"),
                        media_type: Some("application/json".to_owned()),
                    },
                    source_revision: SourceRevision::new(
                        source_path,
                        ContentHash::sha256(b"capture source"),
                    ),
                },
                recurrence: Recurrence::Daily {
                    at_local: jiff::civil::time(9, 0, 0, 0),
                    zone: zone.clone(),
                },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: next_due.clone(),
            });
            self.state.last_runs.insert(
                id,
                last_run.map(|state| captured_last_run(project, id, state, now)),
            );
            let preview = next_due.map_or(RoutineNextRunPreview::Unavailable, |due| {
                RoutineNextRunPreview::Stored {
                    routine: id,
                    revision: RoutineRevision::FIRST,
                    due,
                }
            });
            self.state.previews.insert(id, Ok(preview));
        }
        self.state.rows = rows;
        self.state.loading = false;
        self.state.error = false;
        true
    }

    #[cfg(debug_assertions)]
    fn load_custom_weekly_editor_capture(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.load_last_runs_capture() {
            return false;
        }
        let Some(mut routine) = self.state.rows.first().cloned() else {
            return false;
        };
        let Recurrence::Daily { at_local, zone } = &routine.recurrence else {
            return false;
        };
        routine.recurrence = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Tuesday],
            at_local: *at_local,
            zone: zone.clone(),
        };
        routine.next_due = None;
        let Some(row) = self.state.rows.first_mut() else {
            return false;
        };
        *row = routine.clone();
        self.state
            .previews
            .insert(routine.id, Ok(RoutineNextRunPreview::Unavailable));
        self.open_editor(Some(&routine), window, cx);
        true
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
            self.pending_author = None;
            self.confirm_delete = None;
            self.mutation_busy = false;
            self.mutation_error = None;
            self.revision_conflict = None;
            self.conflict_draft = None;
            self.edit_base_state = EditBaseState::Current;
            #[cfg(debug_assertions)]
            match self.capture_fixture {
                Some(RoutinesCaptureFixture::LoadError) => self.state.error = true,
                Some(RoutinesCaptureFixture::LastRuns) => {
                    if !self.load_last_runs_capture() {
                        self.state.error = true;
                    }
                }
                Some(RoutinesCaptureFixture::LaterPageFailure) => {
                    if !self.load_later_page_failure_capture() {
                        self.state.error = true;
                    }
                }
                Some(RoutinesCaptureFixture::PreviewError) => {
                    if !self.load_preview_error_capture() {
                        self.state.error = true;
                    }
                }
                Some(
                    RoutinesCaptureFixture::PrefilledEditor
                    | RoutinesCaptureFixture::CustomWeeklyEditor,
                ) => {}
                Some(RoutinesCaptureFixture::RefreshedConflict) => {
                    self.load_refreshed_conflict_capture();
                }
                None => self.reload(cx),
            }
            #[cfg(not(debug_assertions))]
            self.reload(cx);
        } else {
            cx.notify();
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.declared_result = None;
        self.declared_result_task = None;
        #[cfg(debug_assertions)]
        if self.capture_fixture.take().is_some() {
            self.state = RoutinesViewState::default();
        }
        self.load_page(0, cx);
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

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(offset) = self.state.next_offset else {
            return;
        };
        self.load_page(offset, cx);
    }

    fn load_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if matches!(
            self.capture_fixture,
            Some(RoutinesCaptureFixture::LaterPageFailure)
        ) {
            self.retry_later_page_capture(offset, cx);
            return;
        }
        #[cfg(debug_assertions)]
        if self.capture_fixture.is_some() {
            return;
        }
        let selection = self.selection;
        let request = CommandId::new();
        #[cfg(test)]
        let page_load_gate = self.page_load_gate.take();
        if offset == 0 {
            self.state.begin(selection, request);
        } else {
            self.state.begin_page(selection, request, offset);
        }
        let data = self.data.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request, offset).await;
            #[cfg(test)]
            if let Some(gate) = page_load_gate {
                gate.0.store(true, std::sync::atomic::Ordering::Release);
                gate.1.notified().await;
            }
            let _ = this.update(cx, |view, cx| {
                if view.state.apply(outcome) {
                    view.load_task = None;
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

    #[cfg(debug_assertions)]
    fn open_new_routine(
        &mut self,
        target: SeatId,
        instruction: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(None, window, cx);
        self.selected_target = Some(target);
        self.weekly = None;
        self.instruction_input
            .update(cx, |input, cx| input.set_value(instruction, window, cx));
        self.editor_error = None;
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

    fn submit_command(&mut self, command: PendingCommand, cx: &mut Context<Self>) {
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
            let _ = this.update(cx, |view, cx| {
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
mod tests {
    use super::presentation::{editor_frequency_label, recurrence_zone_name};
    use super::{
        EditorKeyAction, FrequencyChange, append_zone_label, clock_label,
        edited_recurring_recurrence, editor_key_action, last_run_display, next_run_fallback_label,
        parse_clock, reconcile_unmodified_frequency, short_zone_label, unchanged_one_off,
        weekday_label,
    };
    use chrono::{DateTime, FixedOffset};
    use gpui::{
        AppContext as _, FocusHandle, Focusable as _, IntoElement, Render, div, prelude::*,
    };
    use gpui_component::input::{Textarea, TextareaState};
    use hull_core::{Recurrence, Timestamp};

    fn wait_for_routine_view_idle(
        executor: &tokio::runtime::Runtime,
        window: &mut gpui::VisualTestContext,
        view: &gpui::Entity<super::RoutinesView>,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            executor.block_on(async {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            });
            window.run_until_parked();
            let idle = window.update(|_, cx| {
                let view = view.read(cx);
                !view.state.loading && !view.mutation_busy
            });
            if idle {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "routine view did not finish its load and mutation"
            );
        }
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "Exercises the real mounted Routines edit conflict through refresh and draft review."
    )]
    fn mounted_stale_edit_refreshes_and_preserves_the_draft(test_cx: &mut gpui::TestAppContext) {
        use std::collections::HashMap;

        use hull_core::{
            CommandId, MissedRunPolicy, PinnedRoutineWork, ProjectId, RoutineDefinition, RoutineId,
            RoutineRevision, Scope, SeatId, ValidatedZone,
        };
        use hull_runtime::{CreateRoutineInput, EditRoutineInput, Runtime, RuntimeCommand, Store};

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));

        let root = tempfile::tempdir().expect("test data directory");
        let project = ProjectId::new();
        let seat = SeatId::new();
        let runtime = Runtime::new(
            Store::open(root.path().join("routines-conflict.sqlite")).expect("test store"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test runtime");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test executor");
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Routine conflict test".to_owned(),
                root: Some(root.path().to_owned()),
            }))
            .expect("test project");
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Worker".to_owned(),
                role: "worker".to_owned(),
            }))
            .expect("test seat");
        let authored = executor
            .block_on(runtime.author_routine_input(project, "Complete the task".to_owned()))
            .expect("routine input is authored");
        let now = Timestamp::now();
        let zone = ValidatedZone::parse("Etc/UTC").expect("test time zone is available");
        let routine = RoutineId::new();
        let definition = RoutineDefinition {
            id: routine,
            revision: RoutineRevision::FIRST,
            scope: Scope::new(project, None, None).expect("project scope"),
            target: seat,
            work: PinnedRoutineWork {
                outcome: "Original routine".to_owned(),
                done_condition: "The result is recorded".to_owned(),
                payload: authored.payload,
                source_revision: authored.source_revision,
            },
            recurrence: Recurrence::Daily {
                at_local: jiff::civil::time(9, 0, 0, 0),
                zone: zone.clone(),
            },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: None,
        };
        executor
            .block_on(runtime.create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: now,
                definition: definition.clone(),
            }))
            .expect("routine is created");
        let mut current = definition.clone();
        current.revision = RoutineRevision::FIRST.next().expect("next revision");
        current.work.outcome = "Concurrent update".to_owned();
        current.recurrence = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Tuesday],
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone,
        };
        executor
            .block_on(runtime.edit_routine(EditRoutineInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: RoutineRevision::FIRST,
                scheduled_at: Timestamp::now(),
                definition: current,
            }))
            .expect("another surface updates the routine");

        let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            "Routine conflict test",
        );
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            let shell = cx.new(|cx| {
                crate::shell::AppShell::new(
                    window,
                    cx,
                    crate::launch::AppLaunch {
                        data_dir: None,
                        fixture: Some(crate::fixtures::AppSnapshot::loading(
                            "Routine conflict test".to_owned(),
                        )),
                        provider_usage_fixture: None,
                        capture_decision: None,
                        capture_answered: false,
                        capture_retry_proposal: false,
                    },
                )
            });
            super::RoutinesView::new(
                data,
                HashMap::from([(seat, "Worker".to_owned())]),
                shell.downgrade(),
                window,
                cx,
            )
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        wait_for_routine_view_idle(&executor, window, &view);

        let mut draft_definition = definition.clone();
        draft_definition.revision = RoutineRevision::FIRST.next().expect("next revision");
        draft_definition.work.outcome = "My unsaved draft".to_owned();
        let page_load_gate = std::sync::Arc::new((
            std::sync::atomic::AtomicBool::new(false),
            tokio::sync::Notify::new(),
        ));
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.page_load_gate = Some(page_load_gate.clone());
                view.editing = Some(definition);
                view.selected_target = Some(seat);
                view.weekly = Some(false);
                view.frequency_change = FrequencyChange::Unchanged;
                view.outcome_input.update(cx, |input, cx| {
                    input.set_value("My unsaved draft", window, cx);
                });
                view.editor_open = false;
                view.submit_command(
                    super::PendingCommand::Edit(EditRoutineInput {
                        command_id: CommandId::new(),
                        routine,
                        expected_revision: RoutineRevision::FIRST,
                        scheduled_at: Timestamp::now(),
                        definition: draft_definition,
                    }),
                    cx,
                );
            });
        });
        let gate_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !page_load_gate.0.load(std::sync::atomic::Ordering::Acquire) {
            executor.block_on(async {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            });
            window.run_until_parked();
            assert!(
                std::time::Instant::now() < gate_deadline,
                "routine refresh did not reach the interleaving gate"
            );
        }
        window.update(|window, cx| {
            view.update(cx, |view, cx| view.open_editor(None, window, cx));
        });
        page_load_gate.1.notify_one();
        wait_for_routine_view_idle(&executor, window, &view);
        window.update(|window, cx| window.draw(cx).clear(cx));

        let refreshed = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.revision_conflict,
                view.pending_command.is_none(),
                view.editing.as_ref().map(|item| item.revision),
                view.state.rows.first().map(|item| item.revision),
                view.outcome_input.read(cx).value().to_string(),
                view.edit_base_state == super::EditBaseState::Stale,
                view.mutation_error,
                view.mutation_busy,
            )
        });
        assert_eq!(
            refreshed,
            (
                Some(super::RevisionConflictNotice {
                    stage: super::RevisionConflictStage::Refreshed,
                    edited_routine: Some(routine),
                    edit_rebased: true,
                }),
                true,
                None,
                Some(RoutineRevision::FIRST.next().expect("next revision")),
                String::new(),
                false,
                None,
                false,
            )
        );
        window.update(|window, cx| {
            view.update(cx, |view, cx| view.begin_save(window, cx));
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let replaced = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.editing.is_none(),
                view.outcome_input.read(cx).value().to_string(),
                view.conflict_draft.as_ref().map(|draft| draft.editing.id),
                view.pending_author.is_none(),
                view.editor_error,
            )
        });
        assert_eq!(
            replaced,
            (
                true,
                String::new(),
                Some(routine),
                true,
                Some("Review or discard the preserved draft before saving another routine."),
            )
        );
        let stale_pause = window.update(|_, cx| {
            view.read(cx)
                .state
                .rows
                .first()
                .cloned()
                .expect("refreshed routine is present")
        });
        let mut later_revision = stale_pause.clone();
        later_revision.revision = stale_pause.revision.next().expect("third revision");
        later_revision.work.outcome = "Latest concurrent update".to_owned();
        executor
            .block_on(runtime.edit_routine(EditRoutineInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: stale_pause.revision,
                scheduled_at: Timestamp::now(),
                definition: later_revision,
            }))
            .expect("another surface advances the routine again");
        window.update(|_, cx| {
            view.update(cx, |view, cx| view.pause_or_resume(&stale_pause, cx));
        });
        wait_for_routine_view_idle(&executor, window, &view);
        let still_preserved = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.revision_conflict,
                view.conflict_draft
                    .as_ref()
                    .map(|draft| draft.editing.revision),
                view.conflict_draft
                    .as_ref()
                    .map(|draft| draft.title.clone()),
                view.editing.is_none(),
            )
        });
        assert_eq!(
            still_preserved,
            (
                Some(super::RevisionConflictNotice {
                    stage: super::RevisionConflictStage::Refreshed,
                    edited_routine: Some(routine),
                    edit_rebased: true,
                }),
                Some(
                    RoutineRevision::FIRST
                        .next()
                        .expect("second revision")
                        .next()
                        .expect("third revision")
                ),
                Some("My unsaved draft".to_owned()),
                true,
            )
        );
        window.update(|window, cx| {
            view.update(cx, |view, cx| view.close_editor(window, cx));
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| view.review_conflict_draft(window, cx));
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let restored = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.editor_open,
                view.editing.as_ref().map(|item| item.id),
                view.editing.as_ref().map(|item| item.work.outcome.clone()),
                view.outcome_input.read(cx).value().to_string(),
                view.selected_target,
                view.weekly,
                view.frequency_change,
                view.edit_base_state,
            )
        });
        assert_eq!(
            restored,
            (
                true,
                Some(routine),
                Some("Latest concurrent update".to_owned()),
                "My unsaved draft".to_owned(),
                Some(seat),
                Some(true),
                FrequencyChange::Unchanged,
                super::EditBaseState::Current,
            )
        );
        assert!(window.update(|_, cx| view.read(cx).editor_open));
    }

    struct FocusHarness {
        group: FocusHandle,
        name: FocusHandle,
        instruction: gpui::Entity<TextareaState>,
        instruction_focus: FocusHandle,
        frequency: FocusHandle,
        time: FocusHandle,
        seat: FocusHandle,
        cancel: FocusHandle,
        save: FocusHandle,
        handled_tabs: usize,
    }

    impl Render for FocusHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let control = |label: &'static str, focus: &FocusHandle| {
                div().track_focus(focus).tab_stop(true).child(label)
            };
            div()
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    let action = super::editor_key_action(
                        event.keystroke.key.as_str(),
                        event.keystroke.modifiers.shift,
                        event.keystroke.modifiers.control
                            || event.keystroke.modifiers.alt
                            || event.keystroke.modifiers.platform
                            || event.keystroke.modifiers.function,
                    );
                    match action {
                        EditorKeyAction::Next | EditorKeyAction::Previous => {
                            this.handled_tabs += 1;
                            crate::focus_trap::cycle_focus_within(
                                &this.group,
                                &this.name,
                                action == EditorKeyAction::Previous,
                                window,
                                cx,
                            );
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                        EditorKeyAction::Close | EditorKeyAction::Unhandled => {}
                    }
                }))
                .child(
                    div()
                        .key_context("RoutineEditor")
                        .track_focus(&self.group)
                        .tab_group()
                        .tab_stop(false)
                        .child(control("Name", &self.name))
                        .child(Textarea::new(&self.instruction).h(gpui::px(80.)))
                        .child(control("Frequency", &self.frequency))
                        .child(control("Time", &self.time))
                        .child(control("Seat", &self.seat))
                        .child(control("Cancel", &self.cancel))
                        .child(control("Save", &self.save)),
                )
        }
    }

    fn routine_editor_focus_stops(harness: &FocusHarness) -> [(&'static str, FocusHandle); 7] {
        [
            ("Name", harness.name.clone()),
            ("Instruction", harness.instruction_focus.clone()),
            ("Frequency", harness.frequency.clone()),
            ("Time", harness.time.clone()),
            ("Seat", harness.seat.clone()),
            ("Cancel", harness.cancel.clone()),
            ("Save", harness.save.clone()),
        ]
    }

    #[test]
    fn clock_input_accepts_only_hours_and_minutes_in_range() {
        assert_eq!(parse_clock("09:05"), Some((9, 5)));
        assert_eq!(parse_clock("0:0"), Some((0, 0)));
        assert_eq!(parse_clock("24:00"), None);
        assert_eq!(parse_clock("12:60"), None);
        assert_eq!(parse_clock("noon"), None);
    }

    #[test]
    fn untouched_weekly_edits_preserve_custom_days_and_named_zone() {
        let zone = hull_core::ValidatedZone::parse("America/Los_Angeles")
            .expect("test time zone is available");
        let original = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Tuesday],
            at_local: jiff::civil::time(9, 0, 30, 123_456_789),
            zone: zone.clone(),
        };

        assert_eq!(
            editor_frequency_label(Some(true), false, Some(&original)),
            "Tue"
        );
        assert_eq!(recurrence_zone_name(&original), Some("America/Los_Angeles"));
        assert_eq!(
            edited_recurring_recurrence(&original, true, false, 9, 0),
            Some(original.clone())
        );
        assert_eq!(
            edited_recurring_recurrence(&original, true, false, 10, 30),
            Some(Recurrence::Weekly {
                weekdays: vec![jiff::civil::Weekday::Tuesday],
                at_local: jiff::civil::time(10, 30, 0, 0),
                zone,
            })
        );
    }

    #[test]
    fn explicit_frequency_changes_keep_the_stored_zone() {
        let zone = hull_core::ValidatedZone::parse("America/Los_Angeles")
            .expect("test time zone is available");
        let original = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Tuesday],
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: zone.clone(),
        };

        assert_eq!(
            editor_frequency_label(Some(true), true, Some(&original)),
            "Weekdays"
        );
        assert_eq!(
            edited_recurring_recurrence(&original, false, true, 8, 15),
            Some(Recurrence::Daily {
                at_local: jiff::civil::time(8, 15, 0, 0),
                zone: zone.clone(),
            })
        );
        assert_eq!(
            edited_recurring_recurrence(&original, true, true, 8, 15),
            Some(Recurrence::Weekly {
                weekdays: vec![
                    jiff::civil::Weekday::Monday,
                    jiff::civil::Weekday::Tuesday,
                    jiff::civil::Weekday::Wednesday,
                    jiff::civil::Weekday::Thursday,
                    jiff::civil::Weekday::Friday,
                ],
                at_local: jiff::civil::time(8, 15, 0, 0),
                zone,
            })
        );
    }

    #[test]
    fn conflict_rebase_tracks_latest_frequency_only_when_unchanged() {
        let daily = Recurrence::Daily {
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: hull_core::ValidatedZone::parse("Etc/UTC").expect("test time zone is available"),
        };
        let weekly = Recurrence::Weekly {
            weekdays: vec![jiff::civil::Weekday::Tuesday],
            at_local: jiff::civil::time(9, 0, 0, 0),
            zone: hull_core::ValidatedZone::parse("Etc/UTC").expect("test time zone is available"),
        };

        let mut choice = Some(false);
        reconcile_unmodified_frequency(FrequencyChange::Unchanged, &mut choice, &weekly);
        assert_eq!(choice, Some(true));

        choice = Some(true);
        reconcile_unmodified_frequency(FrequencyChange::Unchanged, &mut choice, &daily);
        assert_eq!(choice, Some(false));

        choice = Some(true);
        reconcile_unmodified_frequency(FrequencyChange::UserSelected, &mut choice, &daily);
        assert_eq!(choice, Some(true));
    }

    #[test]
    fn editing_a_one_off_keeps_its_timestamp_until_its_time_changes() {
        let one_off = Recurrence::OneOff {
            at: Timestamp::now(),
        };
        let time = super::recurrence_time(&one_off);
        let (hour, minute) = parse_clock(&time).expect("formatted one-off time is valid");

        assert_eq!(
            unchanged_one_off(&one_off, hour, minute),
            Some(one_off.clone())
        );
        assert_eq!(unchanged_one_off(&one_off, hour, (minute + 1) % 60), None);
        assert_eq!(
            unchanged_one_off(
                &Recurrence::Daily {
                    at_local: jiff::civil::time(9, 0, 0, 0),
                    zone: hull_core::ValidatedZone::parse("Etc/UTC").unwrap(),
                },
                9,
                0
            ),
            None
        );
    }

    #[test]
    fn weekday_schedule_uses_a_compact_label() {
        assert_eq!(
            append_zone_label("Weekdays 9:00 AM", "Etc/UTC"),
            "Weekdays 9:00 AM UTC"
        );
    }

    #[test]
    fn schedule_labels_always_identify_their_time_zone() {
        assert_eq!(
            append_zone_label("Daily 9:00 AM", "America/Los_Angeles"),
            "Daily 9:00 AM PT"
        );
        assert_eq!(short_zone_label("America/Los_Angeles"), "PT");
        assert_eq!(short_zone_label("America/New_York"), "ET");
    }

    #[test]
    fn schedule_labels_use_readable_weekdays_and_12_hour_clock() {
        assert_eq!(weekday_label(1), "Mon");
        assert_eq!(weekday_label(7), "Sun");
        assert_eq!(clock_label(9, 0), "9:00 AM");
        assert_eq!(clock_label(13, 5), "1:05 PM");
        assert_eq!(clock_label(0, 30), "12:30 AM");
    }

    #[test]
    fn routine_editor_escape_requests_close_without_changing_other_keys() {
        assert_eq!(
            editor_key_action("escape", false, false),
            EditorKeyAction::Close
        );
        assert_eq!(
            editor_key_action("tab", false, false),
            EditorKeyAction::Next
        );
        assert_eq!(
            editor_key_action("tab", true, false),
            EditorKeyAction::Previous
        );
        assert_eq!(
            editor_key_action("escape", true, false),
            EditorKeyAction::Unhandled
        );
    }

    #[gpui::test]
    fn routine_editor_tab_moves_out_of_instruction_and_wraps_within_dialog(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| cx.bind_keys(super::editor_tab_bindings()));
        let (harness, window) = test_cx.add_window_view(|window, cx| {
            let instruction =
                cx.new(|cx| TextareaState::new(window, cx).default_value("Work instruction"));
            let instruction_focus = instruction.read(cx).focus_handle(cx);
            instruction.update(cx, |state, cx| state.focus(window, cx));
            FocusHarness {
                group: cx.focus_handle(),
                name: cx.focus_handle().tab_stop(true),
                instruction,
                instruction_focus,
                frequency: cx.focus_handle().tab_stop(true),
                time: cx.focus_handle().tab_stop(true),
                seat: cx.focus_handle().tab_stop(true),
                cancel: cx.focus_handle().tab_stop(true),
                save: cx.focus_handle().tab_stop(true),
                handled_tabs: 0,
            }
        });
        let stops = window.update(|_, cx| {
            let harness = harness.read(cx);
            routine_editor_focus_stops(harness)
        });
        crate::focus_test_support::assert_tab_cycle(window, &stops, 1);
        window.update(|_, cx| {
            assert_eq!(harness.read(cx).handled_tabs, 14);
            let instruction = harness.read(cx).instruction.clone();
            assert_eq!(instruction.read(cx).value(), "Work instruction");
        });
    }

    #[test]
    fn last_run_uses_local_day_and_keeps_full_timestamp_for_tooltip() {
        use hull_runtime::{RoutineLastRun, RoutineLastRunState};

        let time_zone = FixedOffset::east_opt(2 * 60 * 60).expect("valid offset");
        let now = Timestamp::from_utc(
            DateTime::parse_from_rfc3339("2026-10-25T00:30:00Z")
                .expect("valid current timestamp")
                .to_utc(),
        );
        assert_eq!(
            last_run_display(None, now, &time_zone),
            ("Not run yet".to_owned(), None)
        );
        let run_identity = hull_runtime::RoutineLastRun {
            project: hull_core::ProjectId::new(),
            routine: hull_core::RoutineId::new(),
            occurrence: hull_core::OccurrenceId::new(),
            task: hull_core::TaskId::new(),
            obligation: hull_core::QueueItemId::new(),
            run: hull_core::RunId::new(),
            state: RoutineLastRunState::Failed,
            at: now,
        };
        let (failed, tooltip) = last_run_display(
            Some(RoutineLastRun {
                at: Timestamp::from_utc(
                    DateTime::parse_from_rfc3339("2026-10-24T23:15:00Z")
                        .expect("valid last-run timestamp")
                        .to_utc(),
                ),
                ..run_identity
            }),
            now,
            &time_zone,
        );
        assert_eq!(failed, "Failed · 1:15 AM");
        assert_eq!(
            tooltip.as_deref(),
            Some("Failed · October 25, 2026 at 1:15:00 AM +02:00")
        );

        let (older, _) = last_run_display(
            Some(RoutineLastRun {
                state: RoutineLastRunState::Ok,
                at: Timestamp::from_utc(
                    DateTime::parse_from_rfc3339("2026-10-23T23:15:00Z")
                        .expect("valid older timestamp")
                        .to_utc(),
                ),
                ..run_identity
            }),
            now,
            &time_zone,
        );
        assert_eq!(older, "Succeeded · Oct 24");
    }

    #[test]
    fn declared_result_requires_matching_project_task_and_source_run() {
        let project = hull_core::ProjectId::new();
        let routine = hull_core::RoutineId::new();
        let occurrence = hull_core::OccurrenceId::new();
        let task = hull_core::TaskId::new();
        let obligation = hull_core::QueueItemId::new();
        let run = hull_core::RunId::new();
        let last_run = hull_runtime::RoutineLastRun {
            project,
            routine,
            occurrence,
            task,
            obligation,
            run,
            state: hull_runtime::RoutineLastRunState::Uncertain,
            at: Timestamp::now(),
        };
        let value = |snapshot_project, snapshot_task, completion| {
            super::declared_result_value(
                project,
                routine,
                last_run,
                snapshot_project,
                snapshot_task,
                completion,
            )
        };

        assert_eq!(
            value(project, task, Some(("saved", obligation, run))),
            super::DeclaredResultValue::Text("saved".to_owned())
        );
        assert_eq!(
            value(project, task, None),
            super::DeclaredResultValue::NoDeclaration
        );
        assert_eq!(
            value(
                project,
                task,
                Some(("newer", hull_core::QueueItemId::new(), run))
            ),
            super::DeclaredResultValue::DifferentSource
        );
        assert_eq!(
            value(
                project,
                task,
                Some(("newer run", obligation, hull_core::RunId::new()))
            ),
            super::DeclaredResultValue::DifferentSource
        );
        assert_eq!(
            value(hull_core::ProjectId::new(), task, None),
            super::DeclaredResultValue::BindingMismatch
        );
        assert_eq!(
            super::declared_result_value(
                project,
                hull_core::RoutineId::new(),
                last_run,
                project,
                task,
                None,
            ),
            super::DeclaredResultValue::BindingMismatch
        );
        assert_eq!(
            value(project, hull_core::TaskId::new(), None),
            super::DeclaredResultValue::BindingMismatch
        );
        assert_eq!(
            value(
                project,
                task,
                Some((
                    "x".repeat(super::MAX_DECLARED_RESULT_CHARS + 1).as_str(),
                    obligation,
                    run
                ))
            ),
            super::DeclaredResultValue::Text(format!(
                "{}…",
                "x".repeat(super::MAX_DECLARED_RESULT_CHARS)
            ))
        );
    }

    #[test]
    fn unavailable_active_routine_shows_pending_next_run() {
        assert_eq!(
            next_run_fallback_label(&Ok(hull_runtime::RoutineNextRunPreview::Unavailable)),
            "Next run pending"
        );
    }
}
