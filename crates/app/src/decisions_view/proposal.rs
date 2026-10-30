use super::*;

use crate::theme::{
    CONTROL_HEIGHT, CONTROL_RADIUS, ICON_SIZE, LABEL_SIZE, META_SIZE, SURFACE_RADIUS, spacing,
};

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
            META_SIZE,
        ));
    }
    let ModelProposalContent::Suggested(answer) = &proposal.content else {
        return detail;
    };

    let option_label = snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == answer.option)
        .map_or_else(
            || "Option no longer available".to_owned(),
            |option| option.label.clone(),
        );
    if let Some(message) = terminal_message(&proposal.status, &option_label) {
        return detail.child(proposal_note(message, theme, LABEL_SIZE));
    }
    let current = matches!(&proposal.status, ModelProposalStatus::Proposed)
        && proposal.request_revision == snapshot.request.revision;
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
                .mt(px(spacing::LG))
                .mb(px(spacing::XS))
                .text_size(px(META_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("Hull’s suggestion"),
        )
        .child(card);
    if current {
        detail = detail.child(proposal_actions(this, theme, cx));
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

fn terminal_message(status: &ModelProposalStatus, option_label: &str) -> Option<String> {
    match status {
        ModelProposalStatus::Accepted { at } => Some(format!(
            "You accepted Hull’s suggestion · {option_label} · {}",
            at.as_utc()
                .with_timezone(&chrono::Local)
                .format("%-I:%M %p")
        )),
        ModelProposalStatus::Rejected { at } => Some(format!(
            "You rejected Hull’s suggestion · {option_label} · {}",
            at.as_utc()
                .with_timezone(&chrono::Local)
                .format("%-I:%M %p")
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

fn proposal_actions(
    this: &DecisionsView,
    theme: &Theme,
    cx: &mut Context<DecisionsView>,
) -> gpui::Div {
    let actionable = this.current_proposal_is_actionable();
    let reject_shortcut = cx
        .try_global::<crate::keymap::KeymapState>()
        .and_then(|keymap| {
            crate::keymap::display_state_chord(crate::keymap::ActionId::RejectInbox, keymap)
        });
    let mut actions = div()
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
                .h(px(CONTROL_HEIGHT))
                .border_1()
                .border_color(if actionable {
                    theme.accent
                } else {
                    theme.disabled_border
                })
                .bg(if actionable {
                    theme.accent
                } else {
                    theme.disabled_surface
                })
                .text_color(if actionable {
                    theme.on_accent
                } else {
                    theme.disabled_text
                })
                .disabled(!actionable)
                .on_click(cx.listener(|this, _, _, cx| this.accept_selected(cx))),
        )
        .child(
            Button::new("reject-model-proposal")
                .label("Reject")
                .small()
                .ghost()
                .h(px(CONTROL_HEIGHT))
                .border_1()
                .border_color(if actionable {
                    theme.border_strong
                } else {
                    theme.disabled_border
                })
                .bg(if actionable {
                    theme.surface
                } else {
                    theme.disabled_surface
                })
                .text_color(if actionable {
                    theme.text
                } else {
                    theme.disabled_text
                })
                .disabled(!actionable)
                .on_click(cx.listener(|this, _, _, cx| this.reject_model_proposal(cx))),
        );
    if let Some(shortcut) = reject_shortcut {
        actions = actions.child(
            div()
                .px_1()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(if actionable {
                    theme.border
                } else {
                    theme.disabled_border
                })
                .bg(if actionable {
                    theme.surface
                } else {
                    theme.disabled_surface
                })
                .text_size(px(LABEL_SIZE))
                .text_color(if actionable {
                    theme.text_muted
                } else {
                    theme.disabled_text
                })
                .child(shortcut),
        );
    }
    actions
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
        .relative()
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .p_3()
        .flex()
        .flex_col()
        .gap_2();
    if current {
        card = card.child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(spacing::XXXS))
                .bg(theme.accent),
        );
    }
    card = card.child(proposal_heading(current, theme));
    if let Some(note) = stale_note {
        card = card.child(
            div()
                .text_size(px(LABEL_SIZE))
                .text_color(theme.text_muted)
                .child(note),
        );
    }
    if current {
        card = card.child(
            div()
                .w_full()
                .px_3()
                .py_2()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_size(px(META_SIZE))
                .child(option_label),
        );
    } else {
        card = card.child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .text_color(theme.text_faint)
                .line_through()
                .child(option_label),
        );
    }
    card = card.child(
        div()
            .w_full()
            .min_w_0()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(answer.basis.clone()),
    );
    if evidence.is_some() || evidence_error || !answer.evidence.is_empty() {
        card = card.child(
            div()
                .mt_1()
                .w_full()
                .border_t_1()
                .border_color(theme.border),
        );
    }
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
            .text_size(px(META_SIZE))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(attribution),
    );
    if current {
        heading = heading.child(
            div()
                .h(px(ICON_SIZE))
                .flex()
                .items_center()
                .px_1()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Unevaluated"),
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
    if !answer.evidence.is_empty() {
        card = card.child(
            div()
                .mt_1()
                .text_size(px(META_SIZE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child("Past choices behind this suggestion"),
        );
    }
    if let Some(evidence) = evidence {
        if evidence.is_empty() && !answer.evidence.is_empty() {
            return card.child(
                div()
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_faint)
                    .child("Cited choices are no longer available"),
            );
        }
        for episode in evidence.iter().take(3) {
            let label = match episode.trust() {
                EvidenceTrust::ObservedUserChoice => "Prior choice",
                EvidenceTrust::ExplicitUser => "Prior answer",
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
                            .text_size(px(LABEL_SIZE))
                            .child(format!("{label} · {}", evidence_choice_label(episode))),
                    )
                    .child(
                        div()
                            .text_size(px(LABEL_SIZE))
                            .text_color(theme.text_faint)
                            .child(
                                when.as_utc()
                                    .with_timezone(&chrono::Local)
                                    .format("%b %e")
                                    .to_string(),
                            ),
                    ),
            );
        }
        if answer.evidence.len() > 3 {
            card = card.child(
                div()
                    .text_size(px(LABEL_SIZE))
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
                .text_size(px(LABEL_SIZE))
                .text_color(theme.text_faint)
                .child(label),
        );
    }
    card
}

fn evidence_choice_label(episode: &EvidenceEpisode) -> &str {
    if episode.trust() == EvidenceTrust::ObservedUserChoice {
        episode
            .options()
            .iter()
            .find(|option| option.eq_ignore_ascii_case(episode.selection_or_correction()))
            .map_or(episode.selection_or_correction(), String::as_str)
    } else {
        episode.selection_or_correction()
    }
}
