//! Project-scoped routines list. Runtime owns recurrence expansion and next-run truth.

use std::{collections::HashMap, rc::Rc};

use gpui::{
    Context, Entity, FocusHandle, Focusable, Render, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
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
    OccurrenceId, OccurrenceKey, OccurrenceTiming, PinnedRoutineWork, QueueItemId, Recurrence,
    RoutineDefinition, RoutineId, RoutineRevision, Scope, SeatId, TaskId, Timestamp, ValidatedZone,
    WakeId, format_local_timestamp,
};
use hull_runtime::RoutineNextRunPreview;
use hull_runtime::{
    CreateRoutineInput, DeleteRoutineInput, EditRoutineInput, RunRoutineNowInput,
    SetRoutinePausedInput,
};

use crate::shell::runtime_data::{ProjectSelection, RuntimeProjectData};
use crate::{
    shell::{AppShell, runtime_data::routines::RoutinesViewState},
    theme::{
        BODY_SIZE, DIALOG_WIDTH, ICON_SIZE, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE,
        ROUTINE_NEXT_RUN_WIDTH, ROUTINE_SEAT_MAX_WIDTH, STATUS_DOT_SIZE, SURFACE_RADIUS,
        TITLE_SIZE, Theme, spacing,
    },
};

const ROUTINES_MAX_WIDTH: f32 = 1120.;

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
        Ok("prefilled-editor") => Some(RoutinesCaptureFixture::PrefilledEditor),
        _ => None,
    }
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy)]
enum RoutinesCaptureFixture {
    LoadError,
    LastRuns,
    PrefilledEditor,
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

pub(crate) struct RoutinesView {
    data: RuntimeProjectData,
    selection: ProjectSelection,
    state: RoutinesViewState,
    seat_names: HashMap<SeatId, String>,
    shell: gpui::WeakEntity<AppShell>,
    load_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
    pending_command: Option<PendingCommand>,
    pending_author: Option<PendingAuthor>,
    mutation_busy: bool,
    mutation_error: Option<&'static str>,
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
    #[cfg(debug_assertions)]
    capture_fixture: Option<RoutinesCaptureFixture>,
}

enum EditorReturnTarget {
    Focus(FocusHandle),
    Composer,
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
            pending_command: None,
            pending_author: None,
            mutation_busy: false,
            mutation_error: None,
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
            #[cfg(debug_assertions)]
            capture_fixture,
        };
        #[cfg(debug_assertions)]
        let view = {
            let mut view = view;
            match capture_fixture {
                Some(RoutinesCaptureFixture::LoadError) => view.state.error = true,
                Some(RoutinesCaptureFixture::LastRuns) => {
                    if !view.load_last_runs_capture() {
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
                        None,
                        window,
                        cx,
                    );
                }
                None => view.reload(cx),
            }
            view
        };
        #[cfg(not(debug_assertions))]
        let view = {
            let mut view = view;
            view.reload(cx);
            view
        };
        view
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
                last_run.map(|state| hull_runtime::RoutineLastRun { state, at: now }),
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
            #[cfg(debug_assertions)]
            match self.capture_fixture {
                Some(RoutinesCaptureFixture::LoadError) => self.state.error = true,
                Some(RoutinesCaptureFixture::LastRuns) => {
                    if !self.load_last_runs_capture() {
                        self.state.error = true;
                    }
                }
                Some(RoutinesCaptureFixture::PrefilledEditor) => {}
                None => self.reload(cx),
            }
            #[cfg(not(debug_assertions))]
            self.reload(cx);
        } else {
            cx.notify();
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.capture_fixture.take().is_some() {
            self.state = RoutinesViewState::default();
        }
        self.load_page(0, cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(offset) = self.state.next_offset else {
            return;
        };
        self.load_page(offset, cx);
    }

    fn load_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.capture_fixture.is_some() {
            return;
        }
        let selection = self.selection;
        let request = CommandId::new();
        if offset == 0 {
            self.state.begin(selection, request);
        } else {
            self.state.begin_page(selection, request, offset);
        }
        let data = self.data.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_routines(selection, request, offset).await;
            let _ = this.update(cx, |view, cx| {
                if view.state.apply(outcome) {
                    view.load_task = None;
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
        self.weekly = routine.as_ref().and_then(|item| match &item.recurrence {
            Recurrence::Weekly { .. } => Some(true),
            Recurrence::Daily { .. } => Some(false),
            Recurrence::OneOff { .. } => None,
        });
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
        self.focus_title_after_open = true;
        self.editor_error = if target.is_none() {
            Some("Add a seat to this project before creating a routine.")
        } else {
            None
        };
        cx.notify();
    }

    pub(crate) fn open_new_routine(
        &mut self,
        target: SeatId,
        instruction: String,
        return_focus: Option<&FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(None, window, cx);
        if return_focus.is_some() {
            self.editor_return = Some(EditorReturnTarget::Composer);
        }
        self.selected_target = Some(target);
        self.weekly = None;
        self.instruction_input
            .update(cx, |input, cx| input.set_value(instruction, window, cx));
        self.editor_error = None;
        cx.notify();
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_open = false;
        self.editing = None;
        self.editor_error = None;
        if matches!(&self.editor_return, Some(EditorReturnTarget::Composer)) {
            self.editor_return = None;
            let _ = self.shell.update(cx, |shell, cx| {
                shell.restore_schedule_composer_focus(window, cx);
            });
        } else if let Some(EditorReturnTarget::Focus(focus)) = self.editor_return.take() {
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
        cx.notify();
    }

    fn begin_save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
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
        let recurrence = match (self.weekly, self.editing.as_ref()) {
            (Some(weekly), _) => {
                if let Ok(recurrence) = make_recurrence(weekly, hour, minute) {
                    recurrence
                } else {
                    self.editor_error =
                        Some("The local time zone is unavailable. Try again later.");
                    cx.notify();
                    return;
                }
            }
            (None, Some(original))
                if let Some(recurrence) = unchanged_one_off(&original.recurrence, hour, minute) =>
            {
                recurrence
            }
            (
                None,
                Some(RoutineDefinition {
                    recurrence: Recurrence::OneOff { .. },
                    ..
                }),
            ) => {
                self.editor_error = Some("Choose Daily or Weekdays to change this one-off time.");
                cx.notify();
                return;
            }
            (None, _) => {
                self.editor_error = Some("Choose a recurrence before saving this routine.");
                cx.notify();
                return;
            }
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
                let definition = RoutineDefinition {
                    id: RoutineId::new(),
                    revision: RoutineRevision::FIRST,
                    scope: Scope::new(project, None, None).expect("project scope is valid"),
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
        self.pending_command = Some(command.clone());
        self.mutation_busy = true;
        self.mutation_error = None;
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
                if result.is_ok() {
                    view.pending_command = None;
                    view.reload(cx);
                } else {
                    view.mutation_error = Some("Routine change failed. Retry the same command.");
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn render_rows(&self, compact: bool, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.border)
            .rounded_none();
        let row_count = self.state.rows.len();
        for (index, routine) in self.state.rows.iter().enumerate() {
            rows = rows.child(self.render_row(
                routine,
                self.state.last_runs.get(&routine.id).copied().flatten(),
                index + 1 < row_count,
                compact,
                theme,
                cx,
            ));
        }
        rows.mr(px(spacing::XS))
    }

    fn render_row(
        &self,
        routine: &RoutineDefinition,
        last_run: Option<hull_runtime::RoutineLastRun>,
        has_bottom_border: bool,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let schedule_label = recurrence_label(&routine.recurrence);
        let seat = self
            .seat_names
            .get(&routine.target)
            .cloned()
            .unwrap_or_else(|| "Seat removed".to_owned());
        let preview = self.state.previews.get(&routine.id);
        let next = next_run_label(routine, preview);
        let next_tooltip = next_run_tooltip(routine, preview);
        let title = div()
            .min_w_0()
            .flex_1()
            .truncate()
            .font_weight(gpui::FontWeight::MEDIUM)
            .when(!routine.enabled, |title| title.text_color(theme.text_muted))
            .child(routine.work.outcome.clone())
            .into_any_element();
        let schedule =
            render_schedule_and_seat(schedule_label, seat, routine.id, theme).into_any_element();
        let status = h_flex()
            .w(px(54.))
            .flex_shrink_0()
            .items_center()
            .gap(px(spacing::ICON_GAP))
            .child(
                div()
                    .size(px(STATUS_DOT_SIZE))
                    .rounded_full()
                    .bg(if routine.enabled {
                        theme.status_running
                    } else {
                        theme.text_faint
                    }),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if routine.enabled { "Active" } else { "Paused" }),
            )
            .into_any_element();
        let next = if routine.enabled {
            div()
                .id(format!("routine-next-{}", routine.id))
                .w(px(ROUTINE_NEXT_RUN_WIDTH))
                .flex_shrink_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .truncate()
                .child(next)
                .when_some(next_tooltip, |element, reason| {
                    element
                        .tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx))
                })
                .into_any_element()
        } else {
            div()
                .w(px(ROUTINE_NEXT_RUN_WIDTH))
                .flex_shrink_0()
                .into_any_element()
        };
        let last_run = render_last_run(last_run, routine.id, compact, theme).into_any_element();
        let actions = Self::render_routine_actions(routine, cx).into_any_element();
        let content = if compact {
            compact_routine_row_content(title, schedule, status, next, last_run, actions)
        } else {
            wide_routine_row_content(title, schedule, status, next, last_run, actions)
        };
        let row = crate::hull_row::HullRow::new(format!("routine-row-{}", routine.id), theme)
            .focusable()
            .w_full()
            .min_w_0()
            .items_center()
            .px(px(if compact { spacing::SM } else { spacing::MD }))
            .py(px(spacing::SM))
            .when(has_bottom_border, |row| {
                row.border_b_1().border_color(theme.border)
            });
        row.child(content)
    }

    fn render_routine_actions(routine: &RoutineDefinition, cx: &mut Context<Self>) -> gpui::Div {
        let routine_for_pause = routine.clone();
        let routine_for_delete = routine.clone();
        let routine_for_edit = routine.clone();
        let routine_for_run = routine.clone();
        let pause_handler = Rc::new(
            cx.listener(move |this, _, _, cx| this.pause_or_resume(&routine_for_pause, cx)),
        );
        let edit_handler = Rc::new(cx.listener(move |this, _, window, cx| {
            this.open_editor(Some(&routine_for_edit), window, cx);
        }));
        let delete_handler = Rc::new(cx.listener(move |this, _, _, cx| {
            this.confirm_delete = Some(routine_for_delete.clone());
            cx.notify();
        }));
        let enabled = routine.enabled;
        h_flex()
            .items_center()
            .justify_end()
            .gap(px(spacing::XS))
            .child(
                Button::new(format!("routine-run-{}", routine.id))
                    .label("Run now")
                    .small()
                    .secondary()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_now(&routine_for_run, cx);
                    })),
            )
            .child(
                Button::new(format!("routine-actions-{}", routine.id))
                    .icon(IconName::Ellipsis)
                    .small()
                    .outline()
                    .tooltip("Routine actions")
                    .accessibility_label("Routine actions")
                    .dropdown_menu(move |menu, _, _| {
                        menu.item(PopupMenuItem::new("Edit").on_click({
                            let handler = Rc::clone(&edit_handler);
                            move |event, window, app| handler(event, window, app)
                        }))
                        .item(
                            PopupMenuItem::new(if enabled { "Pause" } else { "Resume" }).on_click(
                                {
                                    let handler = Rc::clone(&pause_handler);
                                    move |event, window, app| handler(event, window, app)
                                },
                            ),
                        )
                        .item(PopupMenuItem::new("Delete").on_click({
                            let handler = Rc::clone(&delete_handler);
                            move |event, window, app| handler(event, window, app)
                        }))
                    }),
            )
    }

    fn render_content(
        &self,
        compact: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut content = div().flex().flex_col().w_full().gap(px(spacing::MD));
        if self.state.loading && self.state.rows.is_empty() {
            content = content.child(
                div()
                    .py(px(spacing::SM))
                    .text_color(theme.text_muted)
                    .child("Loading routines…"),
            );
        } else if self.state.error && self.state.rows.is_empty() {
            content = content.child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Couldn't load routines."),
                    )
                    .child(
                        Button::new("routines-retry")
                            .label("Retry")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            );
        } else if self.state.rows.is_empty() {
            content = content.child(empty_routines_state(theme));
        } else {
            content = content.child(self.render_rows(compact, theme, cx));
            if self.state.error {
                content = content.child(
                    h_flex()
                        .items_center()
                        .gap(px(spacing::SM))
                        .child(
                            div()
                                .text_color(theme.status_error)
                                .child("Couldn't load more routines."),
                        )
                        .child(
                            Button::new("routines-retry-page")
                                .label("Retry")
                                .small()
                                .disabled(self.state.loading)
                                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                        ),
                );
            }
            if self.state.next_offset.is_some() {
                content = content.child(
                    Button::new("routines-load-more")
                        .label(if self.state.loading {
                            "Loading…"
                        } else {
                            "Load more routines"
                        })
                        .small()
                        .disabled(self.state.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                );
            }
        }
        if let Some(error) = self.mutation_error {
            content = content.child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(div().text_color(theme.status_error).child(error))
                    .child(
                        Button::new("routine-mutation-retry")
                            .label("Retry")
                            .small()
                            .disabled(
                                self.mutation_busy
                                    || (self.pending_command.is_none()
                                        && self.pending_author.is_none()),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.retry_command(cx))),
                    ),
            );
        } else if self.mutation_busy {
            content = content.child(div().text_color(theme.text_muted).child("Saving routine…"));
        }
        content.into_any_element()
    }

    fn render_editor(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.editor_open {
            return div().into_any_element();
        }
        let target_name = self
            .selected_target
            .and_then(|id| self.seat_names.get(&id))
            .map_or("No seat available", String::as_str);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0033))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.handle_editor_key_down(event, window, cx);
            }))
            .child(
                div()
                    .key_context("RoutineEditor")
                    .track_focus(&self.editor_focus)
                    .tab_group()
                    .tab_stop(false)
                    .w_full()
                    .max_w(px(520.))
                    .mx(px(spacing::LG))
                    .p(px(spacing::LG))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::SM))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .shadow_lg()
                    .child(
                        div()
                            .text_size(px(TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if self.editing.is_some() {
                                "Edit routine"
                            } else {
                                "New routine"
                            }),
                    )
                    .child(self.render_editor_fields(target_name, theme, cx))
                    .when_some(self.editor_error, |panel, error| {
                        panel.child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.status_error)
                                .child(error),
                        )
                    })
                    .child(self.render_editor_actions(cx)),
            )
            .into_any_element()
    }

    fn render_delete_confirmation(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(routine) = self.confirm_delete.as_ref() else {
            return div().into_any_element();
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0033))
            .child(
                div()
                    .w_full()
                    .max_w(px(DIALOG_WIDTH))
                    .mx(px(spacing::LG))
                    .p(px(spacing::LG))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_color(theme.text)
                    .shadow_lg()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Delete routine?"),
                    )
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "\"{}\" will be removed from this project.",
                                routine.work.outcome
                            )),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(spacing::XS))
                            .child(
                                Button::new("routine-delete-cancel")
                                    .label("Cancel")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("routine-delete-confirm")
                                    .label("Delete")
                                    .small()
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_editor_fields(
        &self,
        target_name: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Name"),
            )
            .child(Input::new(&self.outcome_input).w_full())
            .when(self.editing.is_none(), |panel| {
                panel
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Work instruction"),
                    )
                    .child(Textarea::new(&self.instruction_input).w_full().h(px(96.)))
            })
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Schedule"),
                    )
                    .child(
                        Button::new("routine-frequency")
                            .label(match (self.weekly, self.editing.as_ref()) {
                                (Some(true), _) => "Weekdays",
                                (Some(false), _) => "Daily",
                                (None, Some(RoutineDefinition { recurrence: Recurrence::OneOff { .. }, .. })) => "One-time",
                                (None, _) => "Choose frequency",
                            })
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_weekly(cx))),
                    )
                    .child(Input::new(&self.time_input).w(px(110.)))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("local time"),
                    ),
            )
            .when(
                self.weekly.is_none()
                    && matches!(
                        self.editing.as_ref().map(|item| &item.recurrence),
                        Some(Recurrence::OneOff { .. })
                    ),
                |panel| {
                    panel.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("This one-off keeps its scheduled time. Choose Daily or Weekdays to change it."),
                    )
                },
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Seat"),
                    )
                    .child(
                        Button::new("routine-target")
                            .label(target_name.to_owned())
                            .small()
                            .outline()
                            .disabled(self.seat_names.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.cycle_target(cx))),
                    ),
            )
    }

    fn render_editor_actions(&self, cx: &mut Context<Self>) -> gpui::Div {
        h_flex()
            .justify_end()
            .gap(px(spacing::XS))
            .child(
                Button::new("routine-editor-cancel")
                    .label("Cancel")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
            )
            .child(
                Button::new("routine-editor-save")
                    .label(if self.mutation_busy {
                        "Saving…"
                    } else {
                        "Save routine"
                    })
                    .small()
                    .primary()
                    .disabled(self.mutation_busy || self.selected_target.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_save(window, cx);
                    })),
            )
    }

    fn render_page_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let weak_shell = self.shell.clone();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(spacing::XXS))
                    .child(
                        Button::new("routines-back")
                            .label(self.data.project_name())
                            .small()
                            .ghost()
                            .w_auto()
                            .flex_shrink_0()
                            .px_0()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let _ = weak_shell.update(cx, AppShell::show_project_home);
                            })),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .child("›"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_muted)
                            .text_size(px(META_SIZE))
                            .child("Routines"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .whitespace_nowrap()
                            .text_size(px(PAGE_TITLE_SIZE))
                            .line_height(px(PAGE_TITLE_LINE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Routines"),
                    )
                    .child(
                        Button::new("routines-new")
                            .label("New routine")
                            .primary()
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_editor(None, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Work that runs on a schedule"),
            )
            .into_any_element()
    }

    fn schedule_title_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_title_after_open {
            return;
        }
        self.focus_title_after_open = false;
        cx.on_next_frame(window, |this, window, cx| {
            this.outcome_input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        });
    }
}

impl Render for RoutinesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_title_focus(window, cx);
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let content_max_width = (window.bounds().size.width - px(96.)).min(px(ROUTINES_MAX_WIDTH));
        let header = self.render_page_header(&theme, cx);
        let compact = window.bounds().size.width < px(1_000.);
        let content = self.render_content(compact, &theme, cx);
        let editor = self.render_editor(&theme, cx);
        let delete_confirmation = self.render_delete_confirmation(&theme, cx);

        div()
            .id("routines-view")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .relative()
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(content_max_width)
                        .px(px(spacing::LG))
                        .pt(px(spacing::XXXL))
                        .pb(px(spacing::XL))
                        .flex()
                        .flex_col()
                        .gap(px(spacing::LG))
                        .child(header)
                        .child(content),
                ),
            )
            .child(editor)
            .child(delete_confirmation)
    }
}

fn empty_routines_state(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .py(px(spacing::XS))
        .child(
            Icon::new(IconName::Calendar)
                .size(px(ICON_SIZE))
                .text_color(theme.text_faint),
        )
        .child(
            div()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child("No routines yet"),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Schedule work to run on its own, like a daily review."),
        )
}

fn parse_clock(value: &str) -> Option<(i8, i8)> {
    let (hour, minute) = value.split_once(':')?;
    let hour = hour.parse::<i8>().ok()?;
    let minute = minute.parse::<i8>().ok()?;
    (0..=23).contains(&hour).then_some(())?;
    (0..=59).contains(&minute).then_some(())?;
    Some((hour, minute))
}

fn make_recurrence(weekly: bool, hour: i8, minute: i8) -> Result<Recurrence, ()> {
    let system_zone = jiff::tz::TimeZone::system();
    let zone_name = system_zone.iana_name().unwrap_or("Etc/UTC");
    let zone = ValidatedZone::parse(zone_name).map_err(|_| ())?;
    let at_local = jiff::civil::time(hour, minute, 0, 0);
    if weekly {
        Ok(Recurrence::Weekly {
            weekdays: vec![
                jiff::civil::Weekday::Monday,
                jiff::civil::Weekday::Tuesday,
                jiff::civil::Weekday::Wednesday,
                jiff::civil::Weekday::Thursday,
                jiff::civil::Weekday::Friday,
            ],
            at_local,
            zone,
        })
    } else {
        Ok(Recurrence::Daily { at_local, zone })
    }
}

fn recurrence_time(recurrence: &Recurrence) -> String {
    let time = match recurrence {
        Recurrence::OneOff { at } => {
            let local = at.as_utc().with_timezone(&chrono::Local);
            return local.format("%H:%M").to_string();
        }
        Recurrence::Daily { at_local, .. } | Recurrence::Weekly { at_local, .. } => at_local,
    };
    format!("{:02}:{:02}", time.hour(), time.minute())
}

fn unchanged_one_off(recurrence: &Recurrence, hour: i8, minute: i8) -> Option<Recurrence> {
    (matches!(recurrence, Recurrence::OneOff { .. })
        && recurrence_time(recurrence) == format!("{hour:02}:{minute:02}"))
    .then(|| recurrence.clone())
}

fn compact_routine_row_content(
    title: gpui::AnyElement,
    schedule: gpui::AnyElement,
    status: gpui::AnyElement,
    next: gpui::AnyElement,
    last_run: gpui::AnyElement,
    actions: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(spacing::XS))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(title)
                .child(actions),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(schedule)
                .child(status)
                .child(next),
        )
        .child(last_run)
        .into_any_element()
}

fn render_schedule_and_seat(
    schedule: String,
    seat: String,
    routine_id: RoutineId,
    theme: &Theme,
) -> gpui::Div {
    h_flex()
        .min_w_0()
        .flex_1()
        .gap(px(spacing::XS))
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(schedule),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(theme.text_faint)
                .child("·"),
        )
        .child(
            div()
                .id(format!("routine-seat-{routine_id}"))
                .flex_1()
                .max_w(px(ROUTINE_SEAT_MAX_WIDTH))
                .min_w_0()
                .truncate()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(seat.clone())
                .tooltip(move |window, cx| Tooltip::new(seat.clone()).build(window, cx)),
        )
}

fn wide_routine_row_content(
    title: gpui::AnyElement,
    schedule: gpui::AnyElement,
    status: gpui::AnyElement,
    next: gpui::AnyElement,
    last_run: gpui::AnyElement,
    actions: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(title)
        .child(schedule)
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(spacing::XS))
                .child(
                    h_flex()
                        .w(px(390.))
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(spacing::XS))
                        .child(status)
                        .child(next)
                        .child(last_run),
                )
                .child(actions),
        )
        .into_any_element()
}

fn recurrence_label(recurrence: &hull_core::Recurrence) -> String {
    match recurrence {
        hull_core::Recurrence::OneOff { at } => format!(
            "Once · {} {}",
            at.as_utc()
                .with_timezone(&chrono::Local)
                .format("%a %-I:%M %p"),
            local_zone_label()
        ),
        hull_core::Recurrence::Daily { at_local, zone } => {
            let schedule = format!("Daily {}", clock_label(at_local.hour(), at_local.minute()));
            append_zone_label(&schedule, zone.name())
        }
        hull_core::Recurrence::Weekly {
            weekdays,
            at_local,
            zone,
        } => {
            let weekday_values = weekdays
                .iter()
                .map(|weekday| weekday.to_monday_one_offset())
                .collect::<Vec<_>>();
            let days = match weekday_values.as_slice() {
                [1, 2, 3, 4, 5] => "Weekdays".to_owned(),
                [1, 2, 3, 4, 5, 6, 7] => "Daily".to_owned(),
                _ => weekdays
                    .iter()
                    .map(|weekday| weekday_label(weekday.to_monday_one_offset()))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            let schedule = format!("{days} {}", clock_label(at_local.hour(), at_local.minute()));
            append_zone_label(&schedule, zone.name())
        }
    }
}

fn append_zone_label(schedule: &str, zone: &str) -> String {
    format!("{schedule} {}", short_zone_label(zone))
}

fn local_zone_label() -> String {
    short_zone_label(
        jiff::tz::TimeZone::system()
            .iana_name()
            .unwrap_or("Etc/UTC"),
    )
}

fn short_zone_label(zone: &str) -> String {
    let label = match zone {
        "America/Los_Angeles" | "America/Vancouver" | "America/Tijuana" => "PT",
        "America/Denver" | "America/Edmonton" | "America/Boise" => "MT",
        "America/Chicago" | "America/Winnipeg" | "America/Mexico_City" => "CT",
        "America/New_York" | "America/Toronto" | "America/Detroit" => "ET",
        "America/Phoenix" => "MST",
        "Etc/UTC" | "UTC" => "UTC",
        _ => return zone.rsplit('/').next().unwrap_or(zone).replace('_', " "),
    };
    label.to_owned()
}

fn next_run_label(
    routine: &RoutineDefinition,
    preview: Option<&Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>>,
) -> String {
    let Some(preview) = preview else {
        return "Loading next run…".to_owned();
    };
    let Ok(RoutineNextRunPreview::Stored {
        routine: preview_id,
        revision,
        due,
    }) = preview
    else {
        return next_run_fallback_label(preview).to_owned();
    };
    if *preview_id != routine.id || *revision != routine.revision {
        return "Refreshing next run…".to_owned();
    }
    if due.resolved_at.is_none() {
        return "Time unresolved".to_owned();
    }
    match &due.nominal {
        NominalScheduledOccurrenceKey::OneOff { .. } => {
            let Some(resolved_at) = due.resolved_at else {
                return "No next run".to_owned();
            };
            format!(
                "Next: {} {}",
                resolved_at
                    .as_utc()
                    .with_timezone(&chrono::Local)
                    .format("%a %-I:%M %p"),
                local_zone_label()
            )
        }
        NominalScheduledOccurrenceKey::Recurring {
            local, zone_name, ..
        } => {
            let weekday = weekday_label(local.date().weekday().to_monday_one_offset());
            let time = local.time();
            format!(
                "Next: {} {} {}",
                weekday,
                clock_label(time.hour(), time.minute()),
                short_zone_label(zone_name),
            )
        }
    }
}

fn next_run_fallback_label(
    preview: &Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>,
) -> &'static str {
    match preview {
        Err(crate::shell::runtime_data::ProjectLoadError::Busy) => "Refreshing next run…",
        Err(_) => "Next run unavailable",
        Ok(RoutineNextRunPreview::Missing) => "Routine unavailable",
        Ok(RoutineNextRunPreview::Disabled) => "Paused",
        Ok(RoutineNextRunPreview::Unavailable) => "Next run pending",
        Ok(RoutineNextRunPreview::Stored { due, .. }) if due.resolved_at.is_none() => {
            "Time unresolved"
        }
        Ok(RoutineNextRunPreview::Stored { .. }) => "Refreshing next run…",
    }
}

fn next_run_tooltip(
    routine: &RoutineDefinition,
    preview: Option<&Result<RoutineNextRunPreview, crate::shell::runtime_data::ProjectLoadError>>,
) -> Option<String> {
    let preview = preview?;
    let reason = match preview {
        Err(crate::shell::runtime_data::ProjectLoadError::Busy) => {
            "The routine preview is busy. It will be retried shortly."
        }
        Err(
            crate::shell::runtime_data::ProjectLoadError::Runtime(_)
            | crate::shell::runtime_data::ProjectLoadError::TaskFailed(_),
        ) => "Hull could not load a schedule preview. Try refreshing the project.",
        Err(crate::shell::runtime_data::ProjectLoadError::ExecutorStopped) => {
            "The schedule preview stopped before it could finish."
        }
        Ok(RoutineNextRunPreview::Missing) => "This routine no longer exists.",
        Ok(RoutineNextRunPreview::Disabled) => "This routine is paused.",
        Ok(RoutineNextRunPreview::Unavailable) => {
            "Hull could not determine a future occurrence for this schedule."
        }
        Ok(RoutineNextRunPreview::Stored {
            routine: preview_id,
            revision,
            due,
        }) if *preview_id != routine.id || *revision != routine.revision => {
            "This preview belongs to an earlier version of the routine."
        }
        Ok(RoutineNextRunPreview::Stored { due, .. }) if due.resolved_at.is_none() => {
            "The scheduled local time does not resolve in its time zone."
        }
        Ok(RoutineNextRunPreview::Stored { .. }) => return None,
    };
    Some(reason.to_owned())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EditorKeyAction {
    Close,
    Next,
    Previous,
    Unhandled,
}

fn editor_key_action(key: &str, shift: bool, other_modifiers: bool) -> EditorKeyAction {
    if key.eq_ignore_ascii_case("escape") && !shift && !other_modifiers {
        EditorKeyAction::Close
    } else if key.eq_ignore_ascii_case("tab") && !other_modifiers {
        if shift {
            EditorKeyAction::Previous
        } else {
            EditorKeyAction::Next
        }
    } else {
        EditorKeyAction::Unhandled
    }
}

fn last_run_display<Tz: chrono::TimeZone>(
    last_run: Option<hull_runtime::RoutineLastRun>,
    now: Timestamp,
    timezone: &Tz,
) -> (String, Option<String>)
where
    Tz::Offset: std::fmt::Display,
{
    let Some(last_run) = last_run else {
        return ("Not run yet".to_owned(), None);
    };
    let state = match last_run.state {
        hull_runtime::RoutineLastRunState::Ok => "Succeeded",
        hull_runtime::RoutineLastRunState::Failed => "Failed",
    };
    let formatted = format_local_timestamp(last_run.at, now, timezone);
    (
        format!("{state} · {}", formatted.compact),
        Some(format!("{state} · {}", formatted.full)),
    )
}

fn render_last_run(
    last_run: Option<hull_runtime::RoutineLastRun>,
    routine_id: RoutineId,
    compact: bool,
    theme: &Theme,
) -> impl IntoElement {
    let failed = last_run.is_some_and(|run| run.state == hull_runtime::RoutineLastRunState::Failed);
    let (label, full_tooltip) = last_run_display(last_run, Timestamp::now(), &chrono::Local);
    div()
        .id(format!("routine-last-run-{routine_id}"))
        .when(compact, gpui::Styled::w_full)
        .when(!compact, |element| element.w(px(190.)))
        .flex_shrink_0()
        .flex()
        .when(compact, |element| {
            element.items_center().gap(px(spacing::SM))
        })
        .when(!compact, |element| {
            element.flex_col().gap(px(spacing::XXXS))
        })
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .child("Last run"),
        )
        .when(compact, |element| {
            element.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_faint)
                    .child("·"),
            )
        })
        .child(
            div()
                .id(format!("routine-last-run-value-{routine_id}"))
                .text_size(px(META_SIZE))
                .text_color(if failed {
                    theme.status_error
                } else {
                    theme.text_muted
                })
                .child(label)
                .when_some(full_tooltip, |element, full| {
                    element.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                }),
        )
}

fn weekday_label(monday_one_offset: i8) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .get(usize::try_from(monday_one_offset - 1).unwrap_or_default())
        .copied()
        .unwrap_or("Day")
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
    use super::{
        EditorKeyAction, append_zone_label, clock_label, editor_key_action, last_run_display,
        next_run_fallback_label, parse_clock, short_zone_label, unchanged_one_off, weekday_label,
    };
    use chrono::{DateTime, FixedOffset};
    use gpui::{
        AppContext as _, FocusHandle, Focusable as _, IntoElement, Render, div, prelude::*,
    };
    use gpui_component::input::{Textarea, TextareaState};
    use hull_core::{Recurrence, Timestamp};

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
        let (failed, tooltip) = last_run_display(
            Some(RoutineLastRun {
                state: RoutineLastRunState::Failed,
                at: Timestamp::from_utc(
                    DateTime::parse_from_rfc3339("2026-10-24T23:15:00Z")
                        .expect("valid last-run timestamp")
                        .to_utc(),
                ),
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
            }),
            now,
            &time_zone,
        );
        assert_eq!(older, "Succeeded · Oct 24");
    }

    #[test]
    fn unavailable_active_routine_shows_pending_next_run() {
        assert_eq!(
            next_run_fallback_label(&Ok(hull_runtime::RoutineNextRunPreview::Unavailable)),
            "Next run pending"
        );
    }
}
