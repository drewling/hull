//! Composed seat detail surface, independent of shell navigation.

use gpui::{Context, Entity, Render, Task, Window, div, prelude::*, px};
use hull_core::{
    CommandId, ControlHolderId, SeatAttention, SeatLifecycleState, SeatView as RuntimeSeatView,
    UsageCoverage, ViewAvailability,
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
    terminal_request_target: Option<SeatViewTarget>,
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
            terminal_request_target: None,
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
            self.terminal_request_target = None;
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
        }
        cx.notify();
    }

    fn load_terminal(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.terminal = crate::terminal::TerminalPanel::default();
        self.terminal_request_target = Some(target);
        self.terminal_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_terminal_view(target).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target
                    || this.tab != SeatViewTab::Terminal
                    || outcome.target != target
                {
                    return;
                }
                this.terminal = terminal_panel_from_outcome(outcome);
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

    fn status_label(&self) -> &'static str {
        match self.seat.attention {
            SeatAttention::NeedsAttention { reason } => match reason {
                hull_core::AttentionReason::Waiting => "Waiting",
                hull_core::AttentionReason::Failed => "Failed",
                hull_core::AttentionReason::Stale => "Stale",
                hull_core::AttentionReason::Blocked => "Blocked",
            },
            SeatAttention::Unknown => "Status unknown",
            SeatAttention::None => match &self.seat.lifecycle {
                ViewAvailability::Available(SeatLifecycleState::Awake) => "Running",
                ViewAvailability::Available(SeatLifecycleState::IdlePending) => "Idle pending",
                ViewAvailability::Available(SeatLifecycleState::Dormant) => "Dormant",
                _ => "Status unknown",
            },
        }
    }

    fn model_label(&self) -> &str {
        match &self.seat.route_label {
            ViewAvailability::Available(Some(label)) => label,
            _ => "Model unknown",
        }
    }

    fn cost_label(&self) -> String {
        let ViewAvailability::Available(usage) = &self.seat.usage else {
            return "Cost unknown".to_owned();
        };
        if usage.costs.is_empty() {
            return "Cost not reported".to_owned();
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
        match usage.cost_coverage {
            UsageCoverage::Complete => format!("Cost {amounts}"),
            UsageCoverage::Partial => format!("Known cost {amounts} · partial"),
            UsageCoverage::Unknown => "Cost unknown".to_owned(),
        }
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

impl Render for SeatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.bg)
            .child(
                div()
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
                            .child(format!(
                                "{} · {} · {}",
                                self.seat.display_name,
                                self.data.project_name(),
                                self.status_label()
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.theme.text_muted)
                            .child(format!("{} · {}", self.model_label(), self.cost_label())),
                    ),
            )
            .child(self.render_tabs(cx))
            .child(if self.tab == SeatViewTab::Terminal {
                crate::terminal::render(&self.terminal, &self.theme).into_any_element()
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

fn terminal_panel_from_outcome(
    outcome: crate::shell::runtime_data::TerminalViewLoadOutcome,
) -> crate::terminal::TerminalPanel {
    use crate::terminal::{TerminalAvailability as Availability, TerminalPanel};

    let Ok(session) = outcome.session else {
        return TerminalPanel {
            availability: Availability::Failed,
            ..TerminalPanel::default()
        };
    };
    let Some(session) = session else {
        return TerminalPanel {
            availability: Availability::NoSession,
            ..TerminalPanel::default()
        };
    };

    let mut panel = TerminalPanel {
        availability: if session.ended {
            Availability::Ended
        } else if session.live {
            Availability::Live
        } else {
            Availability::Failed
        },
        output: String::new(),
        cleanup_uncertain: session.cleanup_uncertain,
    };
    match outcome.output {
        Ok(Some(page)) if page.session == session.session => {
            panel.output =
                crate::terminal::visible_output(page.chunks.into_iter().map(|chunk| chunk.bytes));
            if page.gap {
                panel.availability = Availability::RetentionGap;
            } else if page.ended {
                panel.availability = Availability::Ended;
            }
        }
        Ok(Some(_)) => panel.availability = Availability::Failed,
        Ok(None) => {}
        Err(_) => panel.availability = Availability::Failed,
    }
    panel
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
}
