//! Composed seat detail surface, independent of shell navigation.

use std::time::Duration;

use gpui::{Context, Entity, Render, Task, Window, div, prelude::*, px};
use hull_core::{
    CommandId, ControlHolderId, SeatAttention, SeatLifecycleState, SeatUsage,
    SeatView as RuntimeSeatView, UsageCoverage, ViewAvailability,
};
use hull_runtime::ControlLease;

use crate::{
    shell::runtime_data::RuntimeProjectData,
    theme::{CONTROL_RADIUS, Theme},
};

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
    control: ControlPresentation,
    control_request: Option<PendingControlRequest>,
    control_lease: Option<ControlLease>,
    handback_command: Option<CommandId>,
    control_task: Option<Task<()>>,
    transcript: Entity<crate::transcript::TranscriptView>,
    terminal: crate::terminal::TerminalPanel,
    terminal_task: Option<Task<()>>,
    terminal_start_task: Option<Task<()>>,
    terminal_request_target: Option<SeatViewTarget>,
    terminal_cursor: Option<hull_runtime::TerminalCursor>,
    terminal_starting: bool,
    theme: Theme,
}

impl SeatView {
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
        Self {
            data,
            target,
            seat,
            tab: SeatViewTab::Transcript,
            control: ControlPresentation::Observing,
            control_request: None,
            control_lease: None,
            handback_command: None,
            control_task: None,
            transcript,
            terminal: crate::terminal::TerminalPanel::default(),
            terminal_task: None,
            terminal_start_task: None,
            terminal_request_target: None,
            terminal_cursor: None,
            terminal_starting: false,
            theme: *theme,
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
        if self.target != target {
            self.target = target;
            self.control = ControlPresentation::Observing;
            self.control_request = None;
            self.control_lease = None;
            self.handback_command = None;
            self.control_task = None;
            self.terminal = crate::terminal::TerminalPanel::default();
            self.terminal_task = None;
            self.terminal_start_task = None;
            self.terminal_request_target = None;
            self.terminal_cursor = None;
            self.terminal_starting = false;
        }
        self.data = data;
        self.seat = seat;
        if self.tab == SeatViewTab::Terminal && self.terminal_request_target != Some(self.target) {
            self.load_terminal(cx);
        }
        if self.control_lease.is_some() {
            self.control = ControlPresentation::YouHaveControl;
        } else if self.control_request.is_some() {
            self.control = match self.seat.delivery.quiescence {
                hull_core::QuiescenceState::Quiescent => ControlPresentation::ControlReady,
                hull_core::QuiescenceState::Blocked => ControlPresentation::Blocked,
                _ => ControlPresentation::TakingControl,
            };
        }
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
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
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                match result {
                    Ok(request_id) => {
                        this.control_request = Some(PendingControlRequest {
                            request_id: Some(request_id),
                            ..pending
                        });
                        this.control = ControlPresentation::TakingControl;
                    }
                    Err(_) => this.control = ControlPresentation::Blocked,
                }
                cx.notify();
            });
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
        let generation = match &self.seat.generation {
            ViewAvailability::Available(generation) => *generation,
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
            _ => "No current task",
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

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(36.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(self.theme.border)
            .child(tab_button(
                "Transcript",
                SeatViewTab::Transcript,
                self.tab,
                &self.theme,
                cx.listener(|this, _, _, cx| {
                    this.set_tab(SeatViewTab::Transcript, cx);
                }),
            ))
            .child(tab_button(
                "Terminal",
                SeatViewTab::Terminal,
                self.tab,
                &self.theme,
                cx.listener(|this, _, _, cx| {
                    this.set_tab(SeatViewTab::Terminal, cx);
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.bg)
            .child(header)
            .child(self.render_tabs(cx))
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

fn tab_button(
    label: &'static str,
    tab: SeatViewTab,
    active: SeatViewTab,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(label)
        .h(px(28.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(CONTROL_RADIUS))
        .text_size(px(12.))
        .text_color(if tab == active {
            theme.text
        } else {
            theme.text_muted
        })
        .when(tab == active, |element| element.bg(theme.selected))
        .focusable()
        .on_click(on_click)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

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
