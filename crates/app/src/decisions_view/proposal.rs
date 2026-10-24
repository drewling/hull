use super::*;

pub(super) fn render_model_proposal(
    this: &DecisionsView,
    mut detail: gpui::Stateful<gpui::Div>,
    snapshot: &hull_core::DecisionSnapshot,
    theme: &Theme,
    cx: &mut Context<DecisionsView>,
) -> gpui::Stateful<gpui::Div> {
    let Some(proposal) = snapshot.model_proposal.as_ref() else {
        return detail;
    };
    if let ModelProposalContent::Abstained { reason } = &proposal.content {
        return detail.child(proposal_note(
            format!("Hull didn’t suggest an answer: {reason}"),
            theme,
            12.,
        ));
    }
    if let Some(message) = terminal_message(&proposal.status) {
        return detail.child(proposal_note(message, theme, 11.));
    }
    let ModelProposalContent::Suggested(answer) = &proposal.content else {
        return detail;
    };

    let current = matches!(&proposal.status, ModelProposalStatus::Proposed)
        && proposal.request_revision == snapshot.request.revision;
    let option_label = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == answer.option)
        .map_or_else(
            || "Option no longer available".to_owned(),
            |option| option_button_label(&option.label, &answer.payload),
        );
    let evidence_key = (snapshot.request.id, proposal.id);
    let card = render_proposal_card(
        answer,
        option_label,
        current,
        stale_note(&proposal.status, current),
        this.proposal_evidence.get(&evidence_key),
        this.proposal_evidence_errors.contains_key(&evidence_key),
        theme,
    );
    detail = detail
        .child(
            div()
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child("HULL’S SUGGESTION"),
        )
        .child(card);
    if current {
        detail = detail.child(proposal_actions(this, cx));
    }
    detail
}

fn proposal_note(text: String, theme: &Theme, size: f32) -> gpui::Div {
    div()
        .mt_2()
        .text_size(px(size))
        .text_color(theme.text_muted)
        .child(text)
}

fn terminal_message(status: &ModelProposalStatus) -> Option<String> {
    match status {
        ModelProposalStatus::Accepted { at } => Some(format!(
            "Suggestion accepted · {}",
            at.as_utc().format("%b %e")
        )),
        ModelProposalStatus::Rejected { at } => Some(format!(
            "Suggestion rejected · {}",
            at.as_utc().format("%b %e")
        )),
        _ => None,
    }
}

fn stale_note(status: &ModelProposalStatus, current: bool) -> Option<String> {
    match status {
        ModelProposalStatus::Expired { .. } => {
            Some("Expired before it could be reviewed".to_owned())
        }
        ModelProposalStatus::Invalidated { reason, .. } => Some(format!("Out of date · {reason}")),
        ModelProposalStatus::Superseded { .. } => {
            Some("Out of date · replaced by a newer suggestion".to_owned())
        }
        ModelProposalStatus::Proposed if !current => {
            Some("Out of date · this question has changed".to_owned())
        }
        _ => None,
    }
}

fn proposal_actions(this: &DecisionsView, cx: &mut Context<DecisionsView>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            Button::new("accept-model-proposal")
                .label(if this.state.answer_in_flight {
                    "Accepting…"
                } else {
                    "Accept suggestion ↵"
                })
                .small()
                .primary()
                .disabled(this.state.answer_in_flight || this.proposal_transition_in_flight)
                .on_click(cx.listener(|this, _, _, cx| this.accept_selected(cx))),
        )
        .child(
            Button::new("reject-model-proposal")
                .label("Reject X")
                .small()
                .ghost()
                .disabled(this.state.answer_in_flight || this.proposal_transition_in_flight)
                .on_click(cx.listener(|this, _, _, cx| this.reject_model_proposal(cx))),
        )
}

fn render_proposal_card(
    answer: &hull_core::ModelProposalAnswer,
    option_label: String,
    current: bool,
    stale_note: Option<String>,
    evidence: Option<&Vec<EvidenceEpisode>>,
    evidence_error: bool,
    theme: &Theme,
) -> gpui::Div {
    let mut card = div()
        .mt_2()
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .p_3()
        .flex()
        .flex_col()
        .gap_2();
    if current {
        card = card.border_l_2().border_color(theme.accent);
    }
    card = card.child(proposal_heading(current, theme));
    if let Some(note) = stale_note {
        card = card.child(
            div()
                .text_size(px(11.))
                .text_color(theme.text_muted)
                .child(note),
        );
    }
    let option = div()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(12.))
        .child(option_label);
    card = card.child(if current {
        option
    } else {
        option.line_through().text_color(theme.text_faint)
    });
    card = card.child(
        div()
            .w_full()
            .min_w_0()
            .text_size(px(12.))
            .text_color(theme.text_muted)
            .child(answer.basis.clone()),
    );
    render_evidence(card, answer, evidence, evidence_error, theme)
}

fn proposal_heading(current: bool, theme: &Theme) -> gpui::Div {
    let attribution = if current {
        "✦ Suggested by Hull"
    } else {
        "Suggested by Hull"
    };
    let mut heading = div().flex().items_center().justify_between().gap_2().child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(attribution),
    );
    if current {
        heading = heading.child(
            Button::new("proposal-confidence")
                .label("Unevaluated")
                .small()
                .ghost()
                .border_1()
                .border_dashed()
                .border_color(theme.border_strong)
                .tooltip(
                    "Confidence has not been checked against past answers. No score is available.",
                ),
        );
    }
    heading
}

fn render_evidence(
    mut card: gpui::Div,
    answer: &hull_core::ModelProposalAnswer,
    evidence: Option<&Vec<EvidenceEpisode>>,
    evidence_error: bool,
    theme: &Theme,
) -> gpui::Div {
    if let Some(evidence) = evidence {
        if evidence.is_empty() && !answer.evidence.is_empty() {
            return card.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_faint)
                    .child("Cited choices are no longer available"),
            );
        }
        for episode in evidence.iter().take(3) {
            let label = match episode.trust() {
                EvidenceTrust::ObservedUserChoice => "You chose",
                EvidenceTrust::ExplicitUser => "You said",
                EvidenceTrust::ImportedAttributed => "Imported choice",
                EvidenceTrust::AgentInference => "Observed pattern",
            };
            let when = episode
                .occurred_at()
                .unwrap_or_else(|| episode.recorded_at());
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(px(11.))
                            .child(format!("{label} · {}", episode.selection_or_correction())),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.text_faint)
                            .child(when.as_utc().format("%b %e").to_string()),
                    ),
            );
        }
        if answer.evidence.len() > 3 {
            card = card.child(
                div()
                    .text_size(px(10.))
                    .text_color(theme.text_faint)
                    .child(format!("{} more", answer.evidence.len() - 3)),
            );
        }
    } else if !answer.evidence.is_empty() {
        let label = if evidence_error {
            "Couldn’t load cited choices. Use Retry to try again."
        } else {
            "Loading cited choices…"
        };
        card = card.child(
            div()
                .text_size(px(11.))
                .text_color(theme.text_faint)
                .child(label),
        );
    }
    card
}
