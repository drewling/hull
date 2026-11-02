use super::*;

impl DecisionsView {
    pub(super) fn refresh_proposal_evidence(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return;
        };
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return;
        };
        let decision = snapshot.request.id;
        if self
            .proposal_evidence
            .contains_key(&(decision, proposal.id))
            || self
                .proposal_evidence_errors
                .contains_key(&(decision, proposal.id))
        {
            return;
        }
        let model = proposal.model;
        let scope = proposal.scope.clone();
        let ids = answer.evidence.clone();
        let proposal_id = proposal.id;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = data.load_proposal_evidence(model, scope, ids).await.result;
            let _ = this.update(cx, |this, cx| {
                if this.state.selected != Some(decision)
                    || this
                        .state
                        .selected()
                        .and_then(|row| row.model_proposal.as_ref())
                        .map(|p| p.id)
                        != Some(proposal_id)
                {
                    return;
                }
                match result {
                    Ok(evidence) => {
                        this.proposal_evidence
                            .insert((decision, proposal_id), evidence);
                    }
                    Err(error) => {
                        this.proposal_evidence_errors
                            .insert((decision, proposal_id), read_error(&error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn accept_model_proposal(
        &mut self,
        proposal: &UserModelProposal,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return;
        };
        if proposal.request_revision != snapshot.request.revision || !self.state.can_answer() {
            return;
        }
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: snapshot.request.id,
                expected_revision: proposal.request_revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: answer.option,
                payload: answer.payload.clone(),
                proposal: None,
                model_proposal: Some(proposal.pin()),
                note: None,
            },
            fence: None,
            continuation_wake: continuation_wake(&answer.payload, snapshot.blocker_pin.is_some()),
        };
        self.begin_submission(input, cx);
    }

    pub(super) fn reject_model_proposal(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return;
        };
        if !self.state.can_answer() || !matches!(&proposal.status, ModelProposalStatus::Proposed) {
            return;
        }
        self.proposal_transition = Some(TransitionDecisionProposalInput {
            command_id: CommandId::new(),
            decision: snapshot.request.id,
            expected_request_revision: proposal.request_revision,
            expected_proposal: proposal.pin(),
            at: Timestamp::now(),
            transition: ProposalTerminalTransition::Reject,
        });
        self.submit_proposal_transition(cx);
    }

    pub(super) fn submit_proposal_transition(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.proposal_transition.clone() else {
            return;
        };
        if self.proposal_transition_in_flight {
            return;
        }
        self.proposal_transition_in_flight = true;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = data.transition_model_proposal(input).await;
            let _ = this.update(cx, |this, cx| {
                this.proposal_transition_in_flight = false;
                // Capture-only fault injection: the store commits once, then the UI sees an
                // unknown result so the existing Retry path can be captured. Retrying reuses
                // the same command ID and therefore resolves the committed transition safely.
                let result = if this.capture_retry_injection == CaptureRetryInjection::Armed
                    && result.is_ok()
                {
                    this.capture_retry_injection = CaptureRetryInjection::Injected;
                    Err(ProposalTransitionError::Retry(ProjectLoadError::from(
                        hull_runtime::RuntimeError::ShuttingDown,
                    )))
                } else {
                    result
                };
                match result {
                    Ok(_) => {
                        this.proposal_transition = None;
                        this.state.answer_status = None;
                        this.reload(false, cx);
                    }
                    Err(ProposalTransitionError::Stale) => {
                        this.proposal_transition = None;
                        this.state.answer_status =
                            Some("Suggestion is out of date. Review the updated question.".into());
                        this.reload(false, cx);
                    }
                    Err(ProposalTransitionError::Retry(error)) => {
                        this.state.answer_status = Some(read_error(&error).to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
