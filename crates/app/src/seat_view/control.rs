use gpui::Context;
use hull_core::{CommandId, ControlHolderId, ViewAvailability};

use crate::shell::runtime_data::ProjectSelection;

use super::{
    CONTROL_REFRESH_INTERVAL, ControlPresentation, PendingControlRequest, SeatView,
    next_control_refresh_interval,
};

impl SeatView {
    pub(super) fn refresh_control_presentation(&mut self) {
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

    pub(crate) fn take_control(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.control_request {
            self.control_error = None;
            if let Some(request_id) = pending.request_id {
                self.acquire_control(request_id, pending.acquire_command, pending.input, cx);
            } else {
                self.send_control_request(pending, cx);
            }
            return;
        }
        let Some(request) = self.control_request_input() else {
            self.control = ControlPresentation::Blocked;
            self.control_error = Some("Seat control is unavailable for this seat.".to_owned());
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
        self.control_error = None;
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .request_seat_control(pending.command, pending.input)
                .await;
            let should_watch_drain = this.update(cx, |this, cx| {
                if this.target != target {
                    return false;
                }
                let request_id = match result {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        this.control = ControlPresentation::Blocked;
                        this.control_error = Some(format!(
                            "Could not start the control request. Try again. {error}"
                        ));
                        cx.notify();
                        return false;
                    }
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
            let mut refresh_interval = CONTROL_REFRESH_INTERVAL;
            loop {
                cx.background_executor().timer(refresh_interval).await;
                let outcome = data
                    .load_project(ProjectSelection::new(target.project, CommandId::new()))
                    .await;
                let seat = match outcome.result {
                    Ok(snapshot) => snapshot
                        .seats
                        .into_iter()
                        .find(|seat| seat.seat == target.seat),
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.target == target
                                && this.control_request.is_some()
                                && this.control == ControlPresentation::TakingControl
                            {
                                this.control_error = Some(format!(
                                    "Could not check whether {} has finished. Retrying. {error}",
                                    this.seat.display_name
                                ));
                                cx.notify();
                            }
                        });
                        refresh_interval = next_control_refresh_interval(refresh_interval);
                        continue;
                    }
                };
                let Some(seat) = seat else {
                    let _ = this.update(cx, |this, cx| {
                        if this.target == target {
                            this.control = ControlPresentation::Blocked;
                            this.control_error =
                                Some("This seat is no longer available in the project.".to_owned());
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
                        let had_control_error = this.control_error.take().is_some();
                        this.seat = seat;
                        this.refresh_control_presentation();
                        if this.control != previous || had_control_error {
                            cx.notify();
                        }
                        this.control == ControlPresentation::TakingControl
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
                refresh_interval = next_control_refresh_interval(refresh_interval);
            }
        }));
        cx.notify();
    }

    pub(crate) fn hand_back(&mut self, cx: &mut Context<Self>) {
        let Some(lease) = self.control_lease.take() else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.control = ControlPresentation::HandingBack;
        self.control_error = None;
        let command = self.handback_command.unwrap_or_else(CommandId::new);
        self.handback_command = Some(command);
        self.control_task = Some(cx.spawn(async move |this, cx| {
            let result = data.handback_seat_control(command, lease.clone()).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.control_lease = None;
                        this.control_request = None;
                        this.handback_command = None;
                        this.control = ControlPresentation::Observing;
                    }
                    Err(error) => {
                        this.control_lease = Some(lease);
                        this.control = ControlPresentation::YouHaveControl;
                        this.control_error = Some(format!(
                            "Could not hand back control. You still have control of this seat. {error}"
                        ));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn control_request_input(
        &self,
    ) -> Option<crate::shell::runtime_data::SeatControlRequest> {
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
        self.control_error = None;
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
                        this.control_error = None;
                        this.control = if this.control_lease.is_some() {
                            this.composer_error = None;
                            ControlPresentation::YouHaveControl
                        } else {
                            if let Some(mut pending) = this.control_request {
                                pending.acquire_command = CommandId::new();
                                this.control_request = Some(pending);
                            }
                            ControlPresentation::Blocked
                        };
                    }
                    Err(error) => {
                        this.control = ControlPresentation::Blocked;
                        this.control_error = Some(format!(
                            "Could not take control. The seat remains protected. Try again. {error}"
                        ));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
