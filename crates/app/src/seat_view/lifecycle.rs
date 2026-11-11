use gpui::Context;
use hull_core::{RunState, ViewAvailability};

use super::SeatView;

impl SeatView {
    pub(super) fn refresh_run_state(&mut self, cx: &mut Context<Self>) {
        let target = self.target;
        let data = self.data.clone();
        let (_, provisional) = data.subscribe_run_streams();
        self.run_state_task = Some(cx.spawn(async move |this, cx| {
            let state = data.seat_run_state(target).await;
            let _ = this.update(cx, |this, cx| {
                if this.target == target {
                    let state = match state {
                        ViewAvailability::Available(admitted) => {
                            if let Some(admitted) = admitted
                                && this.stream_run != Some(admitted.run)
                                && !this
                                    .pending_sent_draft
                                    .as_ref()
                                    .is_some_and(|pending| pending.run == admitted.run)
                            {
                                match data.observe_admitted_run(admitted, provisional) {
                                    Ok(started) => this.attach_started_run(started, None, cx),
                                    Err(error) => {
                                        tracing::warn!(%error, "Could not observe active seat run")
                                    }
                                }
                            }
                            ViewAvailability::Available(admitted.map(|event| event.run))
                        }
                        ViewAvailability::Unknown => ViewAvailability::Unknown,
                        ViewAvailability::Unavailable => ViewAvailability::Unavailable,
                        ViewAvailability::Unsupported => ViewAvailability::Unsupported,
                    };
                    if let ViewAvailability::Available(current) = &state {
                        if this
                            .stop_requested_for
                            .is_some_and(|(_, run)| Some(run) != *current)
                        {
                            this.stop_requested_for = None;
                        }
                        if this
                            .stop_error
                            .as_ref()
                            .is_some_and(|(_, run, _)| Some(*run) != *current)
                        {
                            this.stop_error = None;
                        }
                    }
                    if target.project.is_none()
                        && let Some(quit) = cx.try_global::<crate::quit_warning::QuitWarningState>()
                    {
                        quit.set_response_active(matches!(
                            state,
                            ViewAvailability::Available(Some(_))
                        ));
                    }
                    this.current_run = state;
                    this.schedule_idle_release(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn observe_admissions(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let (mut admitted, mut provisional) = data.subscribe_run_streams();
        self.admission_task = Some(cx.spawn(async move |this, cx| {
            loop {
                match admitted.recv().await {
                    Ok(admitted) => {
                        if this.update(cx, |view, cx| {
                            if admitted.project != view.target.project || admitted.owner != view.target.seat
                                || view.pending_sent_draft.as_ref().is_some_and(|pending| pending.run == admitted.run)
                                || view.stream_run == Some(admitted.run) {
                                return;
                            }
                            let (_, next_provisional) = data.subscribe_run_streams();
                            let provisional = std::mem::replace(&mut provisional, next_provisional);
                            match data.observe_admitted_run(admitted, provisional) {
                                Ok(started) => view.attach_started_run(started, None, cx),
                                Err(error) => {
                                    tracing::warn!(%error, "Could not attach admitted seat stream");
                                    view.refresh_transcript_for(view.target, cx);
                                    view.refresh_run_state(cx);
                                }
                            }
                        }).is_err() { break; }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if this.update(cx, |view, cx| {
                            view.refresh_transcript_for(view.target, cx);
                            view.refresh_run_state(cx);
                            view.unread |= !view.active;
                            cx.notify();
                        }).is_err() { break; }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.wake_idle(cx);
            self.unread = false;
        } else {
            self.transcript
                .update(cx, |transcript, cx| transcript.hide_question_answers(cx));
        }
        self.schedule_idle_release(cx);
        cx.notify();
    }

    pub(crate) fn has_unread(&self) -> bool {
        self.unread
    }

    pub(crate) fn attach_started_run(
        &mut self,
        mut started: crate::runtime_data::StartedRun,
        authored_message: Option<hull_core::Message>,
        cx: &mut Context<Self>,
    ) {
        if started.project != self.target.project || started.owner != self.target.seat {
            return;
        }
        let run = started.run;
        let target = self.target;
        self.wake_idle(cx);
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut completion = std::mem::replace(&mut started.completion, receiver);
        let completed = completion.try_recv();
        let finished = !matches!(
            completed,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        );
        let superseded = self.stream_run.is_some_and(|current| current != run)
            && (finished
                || started.tool_activity.as_ref().is_some_and(|activity| {
                    activity.snapshot().phase == hull_runtime::ToolActivityPhase::Finished
                }));
        if !superseded {
            self.run_state_task = None;
            self.stream_run = Some(run);
            self.current_run = ViewAvailability::Available(Some(run));
        }
        if !superseded
            && target.project.is_none()
            && let Some(quit) = cx.try_global::<crate::quit_warning::QuitWarningState>()
        {
            quit.set_response_active(true);
        }
        let retained_view = cx.entity();
        cx.spawn(async move |this, cx| {
            let _retained_view = retained_view;
            let result = match completed {
                Ok(result) => Some(result),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => completion.await.ok(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => None,
            };
            let succeeded = matches!(&result, Some(Ok(RunState::Completed)));
            let unknown = result.is_none() || matches!(&result, Some(Ok(RunState::Interrupted)));
            let stopped = matches!(
                &result,
                Some(Ok(RunState::Cancelled))
                    | Some(Err(hull_runtime::RuntimeError::Provider(hull_runtime::ProviderError::Cancelled)))
            );
            let failure = match &result {
                _ if stopped => None,
                Some(Ok(RunState::Failed)) => Some("Couldn't get a reply. Try again when you're ready.".to_owned()),
                Some(Err(error)) => {
                    tracing::warn!(%error, %run, "Seat reply failed");
                    Some("Couldn't get a reply. Try again when you're ready.".to_owned())
                }
                Some(Ok(RunState::Interrupted)) => Some("Run interrupted. Check the conversation before sending again.".to_owned()),
                _ if unknown => Some(
                    "Couldn't confirm the run's outcome. Check the conversation before sending again."
                        .to_owned(),
                ),
                _ => None,
            };
            if let Some(result) = result {
                let _ = sender.send(result);
            }
            let _ = this.update(cx, |this, cx| {
                if this.target == target {
                    if this.stream_run == Some(run) {
                        this.stream_run = None;
                        if let Some(failure) = failure {
                            this.composer_error = Some(failure);
                        }
                        if stopped {
                            this.composer_notice = Some("Stopped".to_owned());
                        }
                    }
                    if unknown {
                        this.discard_pending_sent_draft(run);
                    }
                    if succeeded {
                        if !this.active {
                            this.unread = true;
                        }
                        this.apply_run_transition(target, run, RunState::Completed, cx);
                    }
                    this.refresh_run_state(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        if superseded {
            self.refresh_transcript_for(target, cx);
        } else {
            self.transcript.update(cx, |transcript, cx| {
                transcript.attach_started_run(started, authored_message, cx);
            });
        }
        cx.notify();
    }
}
