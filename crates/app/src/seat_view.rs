//! Composed seat detail surface, independent of shell navigation.

use std::time::Duration;

use gpui::{Context, Entity, FocusHandle, Render, Task, Window, div, prelude::*, px};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName};
use hull_core::{
    CommandId, ControlHolderId, SeatAttention, SeatLifecycleState, SeatUsage,
    SeatView as RuntimeSeatView, UsageCoverage, ViewAvailability,
};
use hull_runtime::{ControlLease, SeatTurnLimit};

use crate::{
    shell::runtime_data::{ProjectSelection, RuntimeProjectData},
    theme::{BODY_SIZE, CONTROL_RADIUS, LABEL_SIZE, META_SIZE, Theme, spacing},
};

const CONTROL_REFRESH_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SeatViewTarget {
    pub project: hull_core::ProjectId,
    pub seat: hull_core::SeatId,
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SeatViewTab {
    #[default]
    Transcript,
    Terminal,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ControlPresentation {
    #[default]
    Observing,
    TakingControl,
    ControlReady,
    YouHaveControl,
    HandingBack,
    Blocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ControlActionState {
    pub presentation: ControlPresentation,
    pub can_take_control: bool,
    pub can_hand_back_control: bool,
}

#[derive(Clone, Copy)]
struct PendingControlRequest {
    command: CommandId,
    acquire_command: CommandId,
    request_id: Option<CommandId>,
    input: crate::shell::runtime_data::SeatControlRequest,
}

pub(crate) struct SeatView {
    data: RuntimeProjectData,
    target: SeatViewTarget,
    seat: RuntimeSeatView,
    tab: SeatViewTab,
    transcript_tab_focus: FocusHandle,
    terminal_tab_focus: FocusHandle,
    control: ControlPresentation,
    control_request: Option<PendingControlRequest>,
    control_lease: Option<ControlLease>,
    handback_command: Option<CommandId>,
    control_task: Option<Task<()>>,
    turn_limit: Option<SeatTurnLimit>,
    turn_limit_loaded: bool,
    turn_limit_busy: bool,
    turn_limit_error: Option<String>,
    turn_limit_load_request: Option<CommandId>,
    turn_limit_request: Option<CommandId>,
    turn_limit_task: Option<Task<()>>,
    turn_limit_decrease_focus: FocusHandle,
    turn_limit_increase_focus: FocusHandle,
    turn_limit_unlimited_focus: FocusHandle,
    turn_limit_default_focus: FocusHandle,
    transcript: Entity<crate::transcript::TranscriptView>,
    todo_view: Entity<crate::seat_todo_view::SeatTodoView>,
    terminal: crate::terminal::TerminalPanel,
    terminal_task: Option<Task<()>>,
    terminal_start_task: Option<Task<()>>,
    terminal_request_target: Option<SeatViewTarget>,
    terminal_cursor: Option<hull_runtime::TerminalCursor>,
    terminal_starting: bool,
    theme: Theme,
}

impl SeatView {
    pub(crate) fn control_action_state(&self) -> ControlActionState {
        ControlActionState {
            presentation: self.control,
            can_take_control: match self.control {
                ControlPresentation::Observing => self.control_request_input().is_some(),
                ControlPresentation::ControlReady | ControlPresentation::Blocked => {
                    self.control_request.is_some()
                }
                ControlPresentation::TakingControl
                | ControlPresentation::YouHaveControl
                | ControlPresentation::HandingBack => false,
            },
            can_hand_back_control: self.control == ControlPresentation::YouHaveControl
                && self.control_lease.is_some(),
        }
    }

    pub(crate) fn control_action_state_for(
        &self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) -> Option<ControlActionState> {
        (self.target.project == project && self.target.seat == seat)
            .then(|| self.control_action_state())
    }

    pub(crate) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let transcript_data = data.clone();
        let transcript_seat = seat.clone();
        let transcript = cx.new(|cx| {
            crate::transcript::TranscriptView::new(
                transcript_data,
                target,
                transcript_seat,
                window,
                cx,
            )
        });
        let todo_view =
            cx.new(|cx| crate::seat_todo_view::SeatTodoView::new(data.clone(), target, theme, cx));
        let mut view = Self {
            data,
            target,
            seat,
            tab: SeatViewTab::Transcript,
            transcript_tab_focus: cx.focus_handle().tab_stop(true),
            terminal_tab_focus: cx.focus_handle().tab_stop(true),
            control: ControlPresentation::Observing,
            control_request: None,
            control_lease: None,
            handback_command: None,
            control_task: None,
            turn_limit: None,
            turn_limit_loaded: false,
            turn_limit_busy: false,
            turn_limit_error: None,
            turn_limit_load_request: None,
            turn_limit_request: None,
            turn_limit_task: None,
            turn_limit_decrease_focus: cx.focus_handle().tab_stop(true),
            turn_limit_increase_focus: cx.focus_handle().tab_stop(true),
            turn_limit_unlimited_focus: cx.focus_handle().tab_stop(true),
            turn_limit_default_focus: cx.focus_handle().tab_stop(true),
            transcript,
            todo_view,
            terminal: crate::terminal::TerminalPanel::default(),
            terminal_task: None,
            terminal_start_task: None,
            terminal_request_target: None,
            terminal_cursor: None,
            terminal_starting: false,
            theme: *theme,
        };
        view.load_turn_limit(cx);
        view
    }

    fn load_turn_limit(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        let request = CommandId::new();
        self.turn_limit_busy = true;
        self.turn_limit_load_request = Some(request);
        self.turn_limit_task = Some(cx.spawn(async move |this, cx| {
            let result = data.seat_turn_limit(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.turn_limit_load_request != Some(request) {
                    return;
                }
                this.turn_limit_load_request = None;
                match result {
                    Ok(limit) => {
                        this.turn_limit = limit;
                        this.turn_limit_loaded = true;
                        this.turn_limit_error = None;
                    }
                    Err(error) => {
                        this.turn_limit = None;
                        this.turn_limit_loaded = true;
                        this.turn_limit_error = Some(error);
                    }
                }
                this.turn_limit_busy = false;
                this.turn_limit_task.take();
                cx.notify();
            });
        }));
    }

    fn update_turn_limit(&mut self, limit: Option<SeatTurnLimit>, cx: &mut Context<Self>) {
        if self.turn_limit_busy {
            return;
        }
        let data = self.data.clone();
        let target = self.target;
        let request = CommandId::new();
        self.turn_limit_busy = true;
        self.turn_limit_error = None;
        self.turn_limit_load_request = None;
        self.turn_limit_request = Some(request);
        self.turn_limit_task = Some(cx.spawn(async move |this, cx| {
            let result = data.set_seat_turn_limit(target.seat, limit).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.turn_limit_request != Some(request) {
                    return;
                }
                match result {
                    Ok(limit) => {
                        this.turn_limit = limit;
                        this.turn_limit_error = None;
                    }
                    Err(error) => this.turn_limit_error = Some(error),
                }
                this.turn_limit_busy = false;
                this.turn_limit_request = None;
                this.turn_limit_task.take();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn adjust_turn_limit(&mut self, increase: bool, cx: &mut Context<Self>) {
        if self.turn_limit_busy {
            return;
        }
        let rounds = match self.turn_limit {
            Some(SeatTurnLimit::Limited(rounds)) => rounds,
            Some(SeatTurnLimit::Unlimited) => return,
            None => 20,
        };
        let next = if increase {
            rounds.checked_add(1)
        } else {
            rounds.checked_sub(1).filter(|rounds| *rounds > 0)
        };
        if let Some(rounds) = next {
            self.update_turn_limit(Some(SeatTurnLimit::Limited(rounds)), cx);
        }
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        target: SeatViewTarget,
        seat: RuntimeSeatView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let transcript_data = data.clone();
        let transcript_seat = seat.clone();
        self.transcript.update(cx, |transcript, cx| {
            transcript.set_target(transcript_data, target, transcript_seat, window, cx);
        });
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_target(data.clone(), target, cx);
        });
        if self.target != target {
            self.target = target;
            self.control = ControlPresentation::Observing;
            self.control_request = None;
            self.control_lease = None;
            self.handback_command = None;
            self.control_task = None;
            self.turn_limit = None;
            self.turn_limit_loaded = false;
            self.turn_limit_busy = false;
            self.turn_limit_error = None;
            self.turn_limit_load_request = None;
            self.turn_limit_request = None;
            self.turn_limit_task = None;
            self.terminal = crate::terminal::TerminalPanel::default();
            self.terminal_task = None;
            self.terminal_start_task = None;
            self.terminal_request_target = None;
            self.terminal_cursor = None;
            self.terminal_starting = false;
        }
        self.data = data;
        self.seat = seat;
        if !self.turn_limit_loaded && !self.turn_limit_busy {
            self.load_turn_limit(cx);
        }
        self.refresh_control_presentation();
        if self.tab == SeatViewTab::Terminal && self.terminal_request_target != Some(self.target) {
            self.load_terminal(cx);
        }
        cx.notify();
    }

    fn refresh_control_presentation(&mut self) {
        if self.control_lease.is_some() {
            self.control = ControlPresentation::YouHaveControl;
        } else if let Some(request) = self.control_request {
            if matches!(self.seat.current_run, ViewAvailability::Available(None)) {
                if request.input.generation.is_some() {
                    // The original run has drained. Keep the persisted request protected,
                    // but require an explicit confirmation against the now-idle seat.
                    self.control_request = None;
                }
                self.control = ControlPresentation::ControlReady;
            } else {
                self.control = match self.seat.delivery.quiescence {
                    hull_core::QuiescenceState::Quiescent => ControlPresentation::ControlReady,
                    hull_core::QuiescenceState::Blocked => ControlPresentation::Blocked,
                    _ => ControlPresentation::TakingControl,
                };
            }
        }
    }

    pub(crate) fn attach_started_run(
        &mut self,
        started: crate::shell::runtime_data::StartedRun,
        cx: &mut Context<Self>,
    ) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
        self.tab = SeatViewTab::Transcript;
        self.transcript.update(cx, |transcript, cx| {
            transcript.attach_started_run(started, cx);
        });
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
        self.todo_view.update(cx, |todo_view, cx| {
            todo_view.set_theme(theme, cx);
        });
        cx.notify();
    }

    pub(crate) fn take_control(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.control_request {
            if let Some(request_id) = pending.request_id {
                self.acquire_control(request_id, pending.acquire_command, pending.input, cx);
            } else {
                self.send_control_request(pending, cx);
            }
            return;
        }
        let Some(request) = self.control_request_input() else {
            self.control = ControlPresentation::Blocked;
            cx.notify();
            return;
        };
        let pending = PendingControlRequest {
            command: CommandId::new(),
            acquire_command: CommandId::new(),
            request_id: None,
            input: request,
        };
        self.control_request = Some(pending);
        self.send_control_request(pending, cx);
    }

    fn send_control_request(&mut self, pending: PendingControlRequest, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::TakingControl;
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .request_seat_control(pending.command, pending.input)
                .await;
            let should_watch_drain = this.update(cx, |this, cx| {
                if this.target != target {
                    return false;
                }
                let Ok(request_id) = result else {
                    this.control = ControlPresentation::Blocked;
                    cx.notify();
                    return false;
                };
                this.control_request = Some(PendingControlRequest {
                    request_id: Some(request_id),
                    ..pending
                });
                this.refresh_control_presentation();
                cx.notify();
                pending.input.generation.is_some()
                    && this.control == ControlPresentation::TakingControl
                    && this.control_request.is_some()
            });
            if !should_watch_drain.unwrap_or(false) {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(CONTROL_REFRESH_INTERVAL)
                    .await;
                let outcome = data
                    .load_project(ProjectSelection::new(target.project, CommandId::new()))
                    .await;
                let seat = match outcome.result {
                    Ok(snapshot) => snapshot
                        .seats
                        .into_iter()
                        .find(|seat| seat.seat == target.seat),
                    Err(_) => continue,
                };
                let Some(seat) = seat else {
                    let _ = this.update(cx, |this, cx| {
                        if this.target == target {
                            this.control = ControlPresentation::Blocked;
                            cx.notify();
                        }
                    });
                    break;
                };
                let keep_watching = this
                    .update(cx, |this, cx| {
                        if this.target != target || this.control_request.is_none() {
                            return false;
                        }
                        let previous = this.control;
                        this.seat = seat;
                        this.refresh_control_presentation();
                        if this.control != previous {
                            cx.notify();
                        }
                        this.control == ControlPresentation::TakingControl
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
            }
        }));
    }

    pub(crate) fn hand_back(&mut self, cx: &mut Context<Self>) {
        let Some(lease) = self.control_lease.take() else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::HandingBack;
        let command = self.handback_command.unwrap_or_else(CommandId::new);
        self.handback_command = Some(command);
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data.handback_seat_control(command, lease.clone()).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                if result.is_ok() {
                    this.control_lease = None;
                    this.control_request = None;
                    this.handback_command = None;
                    this.control = ControlPresentation::Observing;
                } else {
                    this.control_lease = Some(lease);
                    this.control = ControlPresentation::YouHaveControl;
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_tab(&mut self, tab: SeatViewTab, cx: &mut Context<Self>) {
        let changed = self.tab != tab;
        self.tab = tab;
        if changed && tab == SeatViewTab::Terminal {
            self.load_terminal(cx);
        } else if changed {
            self.terminal_task = None;
        }
        cx.notify();
    }

    fn load_terminal(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.terminal = crate::terminal::TerminalPanel::default();
        self.terminal_cursor = None;
        self.terminal_request_target = Some(target);
        self.terminal_task = Some(cx.spawn(async move |this, cx| {
            let mut cursor = None;
            loop {
                let outcome = data.load_terminal_view(target, cursor).await;
                let keep_polling = this
                    .update(cx, |this, cx| {
                        if this.target != target
                            || this.tab != SeatViewTab::Terminal
                            || outcome.target != target
                        {
                            return false;
                        }
                        let (next_cursor, keep_polling) = this.apply_terminal_outcome(outcome);
                        cursor = next_cursor;
                        cx.notify();
                        keep_polling
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }

                cx.background_executor().timer(Duration::from_secs(1)).await;
                if !this
                    .update(cx, |this, _| {
                        this.target == target && this.tab == SeatViewTab::Terminal
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    fn apply_terminal_outcome(
        &mut self,
        outcome: crate::shell::runtime_data::TerminalViewLoadOutcome,
    ) -> (Option<hull_runtime::TerminalCursor>, bool) {
        use crate::terminal::TerminalAvailability as Availability;

        let Ok(session) = outcome.session else {
            self.terminal.availability = Availability::Failed;
            return (self.terminal_cursor, true);
        };
        let Some(session) = session else {
            self.terminal = crate::terminal::TerminalPanel {
                availability: Availability::NoSession,
                ..crate::terminal::TerminalPanel::default()
            };
            self.terminal_cursor = None;
            return (None, false);
        };
        let keep_polling = session.live && !session.ended;

        let session_changed = self
            .terminal_cursor
            .is_some_and(|cursor| cursor.session != session.session);
        let had_retention_gap =
            !session_changed && self.terminal.availability == Availability::RetentionGap;
        if session_changed {
            self.terminal.output.clear();
        }
        self.terminal.cleanup_uncertain = session.cleanup_uncertain;
        self.terminal.availability = if had_retention_gap {
            Availability::RetentionGap
        } else if session.ended {
            Availability::Ended
        } else if session.live {
            Availability::Live
        } else {
            Availability::Failed
        };

        match outcome.output {
            Ok(Some(page)) if page.session == session.session => {
                if page.gap {
                    self.terminal.output.clear();
                }
                let next = crate::terminal::visible_output(
                    page.chunks.into_iter().map(|chunk| chunk.bytes),
                );
                crate::terminal::append_output(&mut self.terminal.output, &next);
                self.terminal_cursor = Some(page.next);
                if page.gap {
                    self.terminal.availability = Availability::RetentionGap;
                } else if page.ended {
                    self.terminal.availability = Availability::Ended;
                }
            }
            Ok(None) => {}
            Ok(Some(_)) | Err(_) => self.terminal.availability = Availability::Failed,
        }
        (self.terminal_cursor, keep_polling)
    }

    fn start_terminal(&mut self, cx: &mut Context<Self>) {
        if self.control_lease.is_none() || self.terminal_starting {
            return;
        }
        let ViewAvailability::Available(generation) = self.seat.generation else {
            return;
        };
        let ViewAvailability::Available(control_revision) = self.seat.delivery.control_revision
        else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.terminal_starting = true;
        self.terminal_start_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .start_terminal(target, generation, control_revision)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                this.terminal_starting = false;
                this.terminal_start_task = None;
                if result.is_ok() {
                    if this.tab == SeatViewTab::Terminal {
                        this.load_terminal(cx);
                    }
                } else {
                    this.terminal.availability = crate::terminal::TerminalAvailability::Failed;
                }
                cx.notify();
            });
        }));
    }

    fn control_request_input(&self) -> Option<crate::shell::runtime_data::SeatControlRequest> {
        let generation = match (&self.seat.current_run, &self.seat.generation) {
            (ViewAvailability::Available(Some(_)), ViewAvailability::Available(generation)) => {
                *generation
            }
            (ViewAvailability::Available(None), _) => None,
            _ => return None,
        };
        let control_revision = match &self.seat.delivery.control_revision {
            ViewAvailability::Available(revision) => *revision,
            _ => return None,
        };
        Some(crate::shell::runtime_data::SeatControlRequest {
            project: self.target.project,
            seat: self.target.seat,
            generation,
            control_revision,
            holder: ControlHolderId::new(),
        })
    }

    fn acquire_control(
        &mut self,
        request_id: CommandId,
        command: CommandId,
        request: crate::shell::runtime_data::SeatControlRequest,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::TakingControl;
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .acquire_seat_control(command, request_id, request)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                match result {
                    Ok(acquisition) => {
                        this.control_lease = acquisition.lease;
                        this.control = if this.control_lease.is_some() {
                            ControlPresentation::YouHaveControl
                        } else {
                            if let Some(mut pending) = this.control_request {
                                pending.acquire_command = CommandId::new();
                                this.control_request = Some(pending);
                            }
                            ControlPresentation::Blocked
                        };
                    }
                    Err(_) => this.control = ControlPresentation::Blocked,
                }
                cx.notify();
            });
        }));
    }

    fn task_title(&self) -> &str {
        match &self.seat.current_task {
            ViewAvailability::Available(Some(task)) => &task.title,
            _ => &self.seat.display_name,
        }
    }

    fn status_label(&self) -> Option<&'static str> {
        status_label(&self.seat)
    }

    fn model_label(&self) -> Option<&str> {
        model_label(&self.seat)
    }

    fn cost_label(&self) -> Option<String> {
        cost_label(&self.seat.usage)
    }

    fn render_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(36.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(self.theme.border)
            .child(tab_button(
                SeatTabButton {
                    label: "Transcript",
                    tab: SeatViewTab::Transcript,
                    active: self.tab,
                },
                &self.theme,
                &self.transcript_tab_focus,
                window,
                cx.listener(|this, _, _, cx| {
                    this.set_tab(SeatViewTab::Transcript, cx);
                }),
                cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if keyboard_button_activation(event) {
                        this.set_tab(SeatViewTab::Transcript, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }),
            ))
            .child(tab_button(
                SeatTabButton {
                    label: "Terminal",
                    tab: SeatViewTab::Terminal,
                    active: self.tab,
                },
                &self.theme,
                &self.terminal_tab_focus,
                window,
                cx.listener(|this, _, _, cx| {
                    this.set_tab(SeatViewTab::Terminal, cx);
                }),
                cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if keyboard_button_activation(event) {
                        this.set_tab(SeatViewTab::Terminal, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }),
            ))
    }
}

fn status_label(seat: &RuntimeSeatView) -> Option<&'static str> {
    match seat.attention {
        SeatAttention::NeedsAttention { reason } => match reason {
            hull_core::AttentionReason::Waiting => Some("Waiting"),
            hull_core::AttentionReason::Failed => Some("Failed"),
            hull_core::AttentionReason::Stale => Some("Stale"),
            hull_core::AttentionReason::Blocked => Some("Blocked"),
        },
        SeatAttention::Unknown => None,
        SeatAttention::None => match seat.current_run {
            ViewAvailability::Available(Some(_)) => Some("Running"),
            _ => match &seat.lifecycle {
                ViewAvailability::Available(SeatLifecycleState::Awake) => Some("Running"),
                ViewAvailability::Available(SeatLifecycleState::IdlePending) => {
                    Some("Idle pending")
                }
                ViewAvailability::Available(SeatLifecycleState::Dormant) => Some("Dormant"),
                _ => None,
            },
        },
    }
}

fn model_label(seat: &RuntimeSeatView) -> Option<&str> {
    match &seat.route_label {
        ViewAvailability::Available(Some(label)) if !label.trim().is_empty() => Some(label),
        _ => None,
    }
}

fn cost_label(availability: &ViewAvailability<SeatUsage>) -> Option<String> {
    let ViewAvailability::Available(usage) = availability else {
        return None;
    };
    if usage.costs.is_empty() || usage.cost_coverage == UsageCoverage::Unknown {
        return None;
    }
    let amounts = usage
        .costs
        .iter()
        .map(|amount| {
            format!(
                "{} {}.{:06}",
                amount.currency.as_str(),
                amount.micros / 1_000_000,
                amount.micros % 1_000_000
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    Some(match usage.cost_coverage {
        UsageCoverage::Complete => format!("Cost {amounts}"),
        UsageCoverage::Partial => format!("At least {amounts}"),
        UsageCoverage::Unknown => return None,
    })
}

impl Render for SeatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut properties = vec![
            self.seat.display_name.clone(),
            self.data.project_name().to_owned(),
        ];
        if let Some(status) = self.status_label() {
            properties.push(status.to_owned());
        }
        let mut header = div()
            .w_full()
            .px(px(18.))
            .py(px(14.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().text_size(px(16.)).child(self.task_title().to_owned()))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.theme.text_muted)
                    .child(properties.join(" · ")),
            );
        if let Some(model) = self.model_label() {
            header = header.child(
                div()
                    .text_size(px(11.))
                    .text_color(self.theme.text_muted)
                    .child(model.to_owned()),
            );
        }
        if let Some(cost) = self.cost_label() {
            header = header.child(
                div()
                    .text_size(px(11.))
                    .text_color(self.theme.text_muted)
                    .child(cost),
            );
        }
        header = header.child(self.render_turn_limit(window, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.bg)
            .child(header)
            .child(self.todo_view.clone())
            .child(self.render_tabs(window, cx))
            .child(if self.tab == SeatViewTab::Terminal {
                crate::terminal::render(
                    &self.terminal,
                    &self.theme,
                    self.control_lease.is_some(),
                    self.terminal_starting,
                    cx.listener(|this, _, _, cx| this.start_terminal(cx)),
                )
                .into_any_element()
            } else {
                self.transcript.clone().into_any_element()
            })
            .child(crate::control_bar::render(
                self.control,
                &self.theme,
                cx.listener(|this, _, _, cx| match this.control {
                    ControlPresentation::YouHaveControl => this.hand_back(cx),
                    _ => this.take_control(cx),
                }),
            ))
    }
}

impl SeatView {
    fn render_turn_limit(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.turn_limit_busy;
        let theme = self.theme;
        let current = match self.turn_limit {
            Some(SeatTurnLimit::Limited(rounds)) => format!("{rounds} rounds"),
            Some(SeatTurnLimit::Unlimited) => "Unlimited".to_owned(),
            None if busy => "Loading…".to_owned(),
            None if self.turn_limit_error.is_some() => "Unavailable".to_owned(),
            None => "20 rounds by default".to_owned(),
        };
        let row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .text_size(px(LABEL_SIZE))
            .text_color(theme.text_muted)
            .child("Unattended tool rounds")
            .child(
                div()
                    .min_w(px(112.))
                    .px(px(spacing::XXXS))
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text)
                    .child(current),
            )
            .child(self.render_turn_limit_controls(window, cx));
        let note = if let Some(error) = &self.turn_limit_error {
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child(format!("Turn limit unavailable: {error}"))
        } else {
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Unattended work only. Interactive messages remain uncapped.")
        };
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .child(row)
            .child(note)
    }

    fn render_turn_limit_controls(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let busy = self.turn_limit_busy;
        let default_rounds = match self.turn_limit {
            Some(SeatTurnLimit::Limited(rounds)) => rounds,
            Some(SeatTurnLimit::Unlimited) | None => 20,
        };
        let unlimited = matches!(self.turn_limit, Some(SeatTurnLimit::Unlimited));
        let known_default = self.turn_limit_loaded && self.turn_limit.is_none();
        let mut controls = div().flex().items_center().gap(px(spacing::XS));
        controls = controls.child(seat_setting_button(
            SeatSettingButton {
                id: "turn-limit-decrease",
                label: "Decrease unattended tool rounds",
                icon: Some(IconName::Minus),
                disabled: busy || unlimited || default_rounds <= 1,
                focus: self.turn_limit_decrease_focus.clone(),
            },
            window,
            &theme,
            cx.listener(|this, _, _, cx| this.adjust_turn_limit(false, cx)),
            cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if keyboard_button_activation(event) {
                    this.adjust_turn_limit(false, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }),
        ));
        controls = controls.child(seat_setting_button(
            SeatSettingButton {
                id: "turn-limit-increase",
                label: "Increase unattended tool rounds",
                icon: Some(IconName::Plus),
                disabled: busy || unlimited || default_rounds == usize::MAX,
                focus: self.turn_limit_increase_focus.clone(),
            },
            window,
            &theme,
            cx.listener(|this, _, _, cx| this.adjust_turn_limit(true, cx)),
            cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if keyboard_button_activation(event) {
                    this.adjust_turn_limit(true, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }),
        ));
        controls = controls.child(seat_setting_button(
            SeatSettingButton {
                id: "turn-limit-unlimited",
                label: "Set unattended tool rounds to unlimited",
                icon: None,
                disabled: busy || unlimited,
                focus: self.turn_limit_unlimited_focus.clone(),
            },
            window,
            &theme,
            cx.listener(|this, _, _, cx| {
                this.update_turn_limit(Some(SeatTurnLimit::Unlimited), cx);
            }),
            cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if keyboard_button_activation(event) {
                    this.update_turn_limit(Some(SeatTurnLimit::Unlimited), cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }),
        ));
        controls = controls.child(seat_setting_button(
            SeatSettingButton {
                id: "turn-limit-default",
                label: "Use the default unattended tool round limit",
                icon: None,
                disabled: busy || known_default,
                focus: self.turn_limit_default_focus.clone(),
            },
            window,
            &theme,
            cx.listener(|this, _, _, cx| this.update_turn_limit(None, cx)),
            cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if keyboard_button_activation(event) {
                    this.update_turn_limit(None, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }),
        ));
        controls
    }
}

struct SeatSettingButton {
    id: &'static str,
    label: &'static str,
    icon: Option<IconName>,
    disabled: bool,
    focus: FocusHandle,
}

fn seat_setting_button(
    spec: SeatSettingButton,
    window: &Window,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_key_activate: impl Fn(&gpui::KeyDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::AnyElement {
    let SeatSettingButton {
        id,
        label,
        icon,
        disabled,
        focus,
    } = spec;
    let button = div()
        .id(id)
        .track_focus(&focus)
        .tab_stop(!disabled)
        .role(gpui::Role::Button)
        .aria_label(label)
        .h(px(28.))
        .when(icon.is_none(), |element| element.px(px(spacing::XS)))
        .when(icon.is_some(), |element| element.w(px(30.)))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if disabled {
            theme.disabled_border
        } else if focus.is_focused(window) {
            theme.focus
        } else {
            theme.border
        })
        .bg(if disabled {
            theme.disabled_surface
        } else {
            theme.bg
        })
        .text_color(if disabled {
            theme.disabled_text
        } else {
            theme.text
        })
        .hover(|style| {
            style.bg(if disabled {
                theme.disabled_surface
            } else {
                theme.hover
            })
        })
        .child(if let Some(icon) = icon {
            Icon::new(icon).size(px(META_SIZE)).into_any_element()
        } else {
            div()
                .text_size(px(LABEL_SIZE))
                .child(label)
                .into_any_element()
        });
    let button = button.tooltip(move |window, cx| Tooltip::new(label).build(window, cx));
    if disabled {
        button.into_any_element()
    } else {
        button
            .on_click(on_click)
            .on_key_down(on_key_activate)
            .into_any_element()
    }
}

fn keyboard_button_activation(event: &gpui::KeyDownEvent) -> bool {
    !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn tab_button(
    spec: SeatTabButton,
    theme: &Theme,
    focus: &FocusHandle,
    window: &Window,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_key_activate: impl Fn(&gpui::KeyDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let SeatTabButton { label, tab, active } = spec;
    div()
        .id(label)
        .track_focus(focus)
        .tab_stop(true)
        .h(px(28.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .text_size(px(META_SIZE))
        .text_color(if tab == active {
            theme.text
        } else {
            theme.text_muted
        })
        .when(tab == active, |element| element.bg(theme.selected))
        .border_1()
        .border_color(if focus.is_focused(window) {
            theme.focus
        } else {
            gpui::rgba(0x0000_0000)
        })
        .on_click(on_click)
        .on_key_down(on_key_activate)
        .child(label)
}

#[derive(Clone, Copy)]
struct SeatTabButton {
    label: &'static str,
    tab: SeatViewTab,
    active: SeatViewTab,
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use gpui::Modifiers;
    use hull_core::{
        Actor, AttemptId, ContentBlock, ContentHash, DeliveryGuardState, DeliveryPolicy,
        HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, Message, MessageId,
        ProjectRelativePath, QueueItemId, Role, Scope, SourceRevision, ViewAvailability,
    };
    use hull_providers::{
        Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
        ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
        RouteCapabilities, RouteId,
    };
    use hull_runtime::{
        DeliverSeatMessageInput, ProviderRegistration, Runtime, RuntimeCommand,
        SeatMessageDelivery, SeatMessageExecution, ShutdownMode, SubmitHeldDeliveryInput,
    };
    use hull_store::Store;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tempfile::TempDir;
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    struct KeyboardButtonHarness {
        stepper_focus: FocusHandle,
        tab_focus: FocusHandle,
        activations: Arc<AtomicUsize>,
        theme: Theme,
    }

    impl Render for KeyboardButtonHarness {
        fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let stepper_activations = self.activations.clone();
            let tab_activations = self.activations.clone();
            div()
                .child(seat_setting_button(
                    SeatSettingButton {
                        id: "keyboard-stepper-test",
                        label: "Increase unattended tool rounds",
                        icon: Some(IconName::Plus),
                        disabled: false,
                        focus: self.stepper_focus.clone(),
                    },
                    window,
                    &self.theme,
                    move |_, _, _| {
                        stepper_activations.fetch_add(1, Ordering::SeqCst);
                    },
                    {
                        let activations = self.activations.clone();
                        move |event, window, cx| {
                            if keyboard_button_activation(event) {
                                activations.fetch_add(1, Ordering::SeqCst);
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                        }
                    },
                ))
                .child(tab_button(
                    SeatTabButton {
                        label: "Keyboard tab",
                        tab: SeatViewTab::Transcript,
                        active: SeatViewTab::Transcript,
                    },
                    &self.theme,
                    &self.tab_focus,
                    window,
                    move |_, _, _| {
                        tab_activations.fetch_add(1, Ordering::SeqCst);
                    },
                    {
                        let activations = self.activations.clone();
                        move |event, window, cx| {
                            if keyboard_button_activation(event) {
                                activations.fetch_add(1, Ordering::SeqCst);
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                        }
                    },
                ))
        }
    }

    #[gpui::test]
    fn turn_limit_and_tab_buttons_activate_on_enter_when_focused(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let activations = Arc::new(AtomicUsize::new(0));
        let (harness, window) = test_cx.add_window_view(|_, cx| KeyboardButtonHarness {
            stepper_focus: cx.focus_handle(),
            tab_focus: cx.focus_handle(),
            activations: activations.clone(),
            theme: Theme::for_appearance(gpui::WindowAppearance::Light, false),
        });

        window.update(|window, cx| {
            let focus = harness.read(cx).stepper_focus.clone();
            focus.focus(window, cx);
        });
        window.simulate_keystrokes("enter");
        window.simulate_keystrokes("space");
        window.run_until_parked();
        assert_eq!(activations.load(Ordering::SeqCst), 2);

        window.update(|window, cx| {
            let focus = harness.read(cx).tab_focus.clone();
            focus.focus(window, cx);
        });
        window.simulate_keystrokes("enter");
        window.simulate_keystrokes("space");
        window.run_until_parked();
        assert_eq!(activations.load(Ordering::SeqCst), 4);
    }

    struct GatedSeatProvider {
        started: Arc<Notify>,
        release: Arc<Notify>,
        calls: Arc<AtomicUsize>,
    }

    impl Provider for GatedSeatProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let started = self.started.clone();
            let release = self.release.clone();
            let calls = self.calls.clone();
            Box::pin(async move {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    started.notify_one();
                    Ok(Box::pin(stream::once(async move {
                        release.notified().await;
                        Ok(ProviderEvent::Completed)
                    })) as ProviderStream)
                } else {
                    Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta("held input accepted".into())),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream)
                }
            })
        }
    }

    fn takeover_test_route() -> Route {
        Route::new(
            RouteId::from("seat-takeover-test-route"),
            ProviderId::from("seat-takeover-test-provider"),
            "https://example.invalid",
            "fixture-model",
            None,
            RouteCapabilities {
                required: CapabilityRequirements::from_iter([Capability::Streaming]),
                available: CapabilityAvailability::from_iter([Capability::Streaming]),
            },
        )
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This verifies rendered seat actions against durable Runtime control and delivery behavior."
    )]
    async fn taking_control_protects_held_delivery_until_handback_and_replays_once(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);
        let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();

        let directory = TempDir::new().unwrap();
        let artifact_root = directory.path().join("artifacts");
        let database = directory.path().join("hull.sqlite3");
        let project = hull_core::ProjectId::new();
        let seat_id = hull_core::SeatId::new();
        let task = hull_core::TaskId::new();
        let delivery = HeldDeliveryId::new();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let provider_started = Arc::new(Notify::new());
        let provider_release = Arc::new(Notify::new());
        let store = Store::open(&database).unwrap();
        let runtime = Runtime::new(
            store.clone(),
            &artifact_root,
            vec![takeover_test_route()],
            vec![ProviderRegistration {
                id: ProviderId::from("seat-takeover-test-provider"),
                name: "seat-takeover-fixture".into(),
                adapter: Arc::new(GatedSeatProvider {
                    started: provider_started.clone(),
                    release: provider_release.clone(),
                    calls: provider_calls.clone(),
                }),
            }],
        )
        .unwrap();
        tokio_runtime
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Control proof".into(),
                root: Some(directory.path().to_owned()),
            }))
            .unwrap();
        tokio_runtime
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: seat_id,
                name: "Builder".into(),
                role: "implementer".into(),
            }))
            .unwrap();
        tokio_runtime
            .block_on(runtime.submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "Active work".into(),
                queue_item: QueueItemId::new(),
                owner: seat_id,
            }))
            .unwrap();
        tokio_runtime
            .block_on(runtime.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat_id,
                None,
                0,
                DeliveryPolicy::Paused,
            ))
            .unwrap();
        tokio_runtime
            .block_on(runtime.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat_id,
                None,
                1,
                DeliveryPolicy::Automatic,
            ))
            .unwrap();

        let run = hull_core::RunId::new();
        let initial_generate = {
            let runtime = runtime.clone();
            tokio_runtime.spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run,
                        attempt: AttemptId::new(),
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner: seat_id,
                        route: RouteId::from("seat-takeover-test-route"),
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                            ContentHash::sha256(b"seat takeover fixture route"),
                        ),
                        messages: Vec::new(),
                        effort: None,
                        max_output_tokens: Some(8),
                    })
                    .await
            })
        };
        tokio_runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(3), provider_started.notified()).await
            })
            .expect("fake provider entered its active stream");

        let snapshot = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        let seat = snapshot.seats[0].clone();
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        let data = crate::shell::runtime_data::RuntimeProjectData::for_test(
            runtime.clone(),
            tokio_runtime.handle().clone(),
            project,
            "Control proof",
        );
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (view, test_cx) = test_cx.add_window_view(|window, cx| {
            SeatView::new(data.clone(), target, seat.clone(), &theme, window, cx)
        });
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("Take control action is rendered");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control_request
                    .is_some_and(|request| request.request_id.is_some())
            })
            .await;

        let protected = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert_eq!(
            protected.seats[0].delivery.effective_guard,
            DeliveryGuardState::Protected,
            "the rendered takeover request immediately protects delivery"
        );
        provider_release.notify_one();
        tokio_runtime.block_on(initial_generate).unwrap().unwrap();
        let quiescent = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert!(matches!(
            quiescent.seats[0].current_run,
            ViewAvailability::Available(None)
        ));
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::ControlReady
            })
            .await;
        view.update_in(test_cx, |view, window, cx| {
            view.set_target(data.clone(), target, quiescent.seats[0].clone(), window, cx);
        });
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("a fresh takeover request is available after the run drains");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::ControlReady
            })
            .await;
        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("the drained seat requests explicit takeover confirmation");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::YouHaveControl
            })
            .await;

        let controlled = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        assert_eq!(
            controlled.seats[0].delivery.effective_guard,
            DeliveryGuardState::Protected
        );
        let ViewAvailability::Available(control_revision) =
            controlled.seats[0].delivery.control_revision
        else {
            panic!("control lease persists a control revision");
        };
        let held_record = match tokio_runtime
            .block_on(runtime.deliver_seat_message(DeliverSeatMessageInput {
                command_id: CommandId::new(),
                delivery,
                project,
                seat: seat_id,
                expected_generation: None,
                expected_control_revision: control_revision,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "send after handback".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: hull_core::RunId::new(),
                    attempt: AttemptId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    route: RouteId::from("seat-takeover-test-route"),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                        ContentHash::sha256(b"seat takeover fixture route"),
                    ),
                    max_output_tokens: Some(32),
                },
            }))
            .unwrap()
        {
            SeatMessageDelivery::Held { record, .. } => record,
            SeatMessageDelivery::Submitted { .. } => {
                panic!("message sent while the user controls the seat must be held")
            }
        };
        assert_eq!(held_record.id, delivery);
        assert_eq!(held_record.reason, HeldDeliveryReason::DeliveryPaused);
        assert_eq!(held_record.disposition, HeldDeliveryDisposition::Held);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        let submit_command = CommandId::new();
        let submit = SubmitHeldDeliveryInput {
            command_id: submit_command,
            delivery: held_record.id,
            seat: seat_id,
            expected_delivery_revision: held_record.revision,
            expected_generation: None,
            expected_control_revision: control_revision,
            actor: Actor::User,
            run: hull_core::RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            route: RouteId::from("seat-takeover-test-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/takeover.toml").unwrap(),
                ContentHash::sha256(b"seat takeover fixture route"),
            ),
            max_output_tokens: Some(32),
        };
        assert!(matches!(
            tokio_runtime.block_on(runtime.submit_held_delivery(submit.clone())),
            Err(hull_runtime::RuntimeError::Store(
                hull_store::StoreError::ControlBlocked
            ))
        ));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert!(matches!(
            store
                .held_delivery(project, seat_id, delivery)
                .unwrap()
                .disposition,
            HeldDeliveryDisposition::Held
        ));

        test_cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = test_cx
            .debug_bounds("seat-control-action")
            .expect("Hand back action is rendered");
        test_cx.simulate_click(bounds.center(), Modifiers::default());
        test_cx
            .condition(&view, |view, _| {
                view.control == ControlPresentation::Observing
            })
            .await;
        let after_handback = tokio_runtime
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap();
        let ViewAvailability::Available(released_control_revision) =
            after_handback.seats[0].delivery.control_revision
        else {
            panic!("handback persists a control revision");
        };
        let released_submit = SubmitHeldDeliveryInput {
            expected_control_revision: released_control_revision,
            ..submit.clone()
        };
        let receipt = tokio_runtime
            .block_on(runtime.submit_held_delivery(released_submit.clone()))
            .unwrap();
        assert_eq!(receipt.command_id, submit_command);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            tokio_runtime
                .block_on(runtime.submit_held_delivery(released_submit.clone()))
                .unwrap(),
            receipt,
            "replaying the same held message returns its original receipt"
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert!(matches!(
            store.held_delivery(project, seat_id, delivery).unwrap().disposition,
            HeldDeliveryDisposition::Submitted { new_command, .. } if new_command == submit_command
        ));

        tokio_runtime
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .unwrap();
        drop(view);
        drop(runtime);
        drop(store);
    }

    #[test]
    fn selected_tab_is_explicit_and_defaults_to_transcript() {
        assert_eq!(SeatViewTab::default(), SeatViewTab::Transcript);
        assert_ne!(SeatViewTab::Transcript, SeatViewTab::Terminal);
    }

    #[test]
    fn header_status_matches_active_run_and_omits_unknown_state() {
        let mut seat = seat_view_with_route(ViewAvailability::Unknown);
        seat.lifecycle = ViewAvailability::Unknown;
        assert_eq!(status_label(&seat), None);

        seat.current_run = ViewAvailability::Available(Some(hull_core::RunId::new()));
        assert_eq!(status_label(&seat), Some("Running"));
    }

    #[test]
    fn unknown_model_and_cost_are_omitted() {
        assert_eq!(
            model_label(&seat_view_with_route(ViewAvailability::Unknown)),
            None
        );
        assert_eq!(cost_label(&ViewAvailability::Unknown), None);
        assert_eq!(cost_label(&usage_with_cost(UsageCoverage::Unknown)), None);
    }

    #[test]
    fn partial_cost_is_labeled_as_a_lower_bound() {
        let usage = usage_with_cost(UsageCoverage::Partial);
        assert_eq!(cost_label(&usage).as_deref(), Some("At least USD 1.250000"));
    }

    fn usage_with_cost(coverage: UsageCoverage) -> ViewAvailability<SeatUsage> {
        ViewAvailability::Available(SeatUsage {
            status: hull_core::UsageStatus::ProviderReported,
            token_coverage: UsageCoverage::Unknown,
            tokens: None,
            cost_coverage: coverage,
            costs: vec![hull_core::CostAmount {
                micros: 1_250_000,
                currency: hull_core::CurrencyCode::new("USD").unwrap(),
            }],
            catalog_revisions: Vec::new(),
        })
    }

    fn seat_view_with_route(route: ViewAvailability<Option<String>>) -> RuntimeSeatView {
        use hull_core::{
            DeliveryGuardState, DeliveryPolicy, ExecutionState, LastActivity, QuiescenceState,
            SeatAttention, SeatDeliveryControl, SeatLifecycleState,
        };
        RuntimeSeatView {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "Seat".into(),
            lifecycle: ViewAvailability::Available(SeatLifecycleState::Awake),
            attention: SeatAttention::None,
            current_task: ViewAvailability::Available(None),
            current_run: ViewAvailability::Available(None),
            route_label: route,
            last_activity: LastActivity::Unknown,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Unknown,
                execution: ExecutionState::Unknown,
                quiescence: QuiescenceState::Unknown,
                control_revision: ViewAvailability::Unknown,
                held_delivery_count: ViewAvailability::Unknown,
                reason: None,
            },
        }
    }
}
