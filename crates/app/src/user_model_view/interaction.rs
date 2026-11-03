//! Key, focus and selection rules for the user model screen. Pure functions
//! here so the tests can exercise them without a window.

use gpui::{Context, FocusHandle, Window};
use hull_core::{EvidenceEpisode, ModelDimension, ModelScope};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UserModelTabStop {
    Scope,
    Learn,
    Suggest,
    Update,
    Beliefs,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum UserModelActivity {
    #[default]
    Idle,
    Mutating,
    Updating,
}

impl UserModelActivity {
    pub(super) fn is_busy(self) -> bool {
        self != Self::Idle
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UpdateKeyAction {
    Activate,
    Ignore,
}

pub(super) fn update_key_action(
    key: &str,
    is_held: bool,
    chord: CorrectionKeyChord,
    disabled: bool,
) -> UpdateKeyAction {
    if disabled || is_held || chord != CorrectionKeyChord::Plain {
        return UpdateKeyAction::Ignore;
    }
    match key {
        "enter" | "space" => UpdateKeyAction::Activate,
        _ => UpdateKeyAction::Ignore,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UpdateReadiness {
    Loading,
    Ready,
    MissingRoute,
}

pub(super) fn model_controls_status(has_snapshot: bool, loading: bool) -> Option<&'static str> {
    if loading {
        Some("Loading…")
    } else if !has_snapshot {
        Some("Status unavailable")
    } else {
        None
    }
}

pub(super) fn model_controls_enabled(
    has_snapshot: bool,
    loading: bool,
    failed: bool,
    activity: UserModelActivity,
) -> bool {
    activity == UserModelActivity::Idle
        && !failed
        && model_controls_status(has_snapshot, loading).is_none()
}

pub(super) fn model_update_state_reason(
    has_snapshot: bool,
    loading: bool,
    failed: bool,
) -> Option<&'static str> {
    if failed {
        Some("Retry loading first.")
    } else if loading {
        Some("Loading…")
    } else if !has_snapshot {
        Some("Status unavailable.")
    } else {
        None
    }
}

pub(super) fn update_disabled_reason(
    activity: UserModelActivity,
    scope: &ModelScope,
    learning: bool,
    use_model: bool,
    readiness: UpdateReadiness,
) -> Option<&'static str> {
    if activity == UserModelActivity::Updating {
        return None;
    }
    if activity == UserModelActivity::Mutating {
        return Some("Wait for the current change to finish before rebuilding.");
    }
    if !matches!(scope, ModelScope::Project(_)) {
        return Some("Switch to This project to rebuild the model.");
    }
    if !learning {
        return Some("Turn on Learn to rebuild your model.");
    }
    if !use_model {
        return Some("Turn on Suggest answers to rebuild your model.");
    }
    match readiness {
        UpdateReadiness::Loading => Some("Wait for the model to finish loading before rebuilding."),
        UpdateReadiness::MissingRoute => {
            Some("Connect or sign in to a provider to rebuild your model.")
        }
        UpdateReadiness::Ready => None,
    }
}

pub(super) fn next_user_model_tab_stop(
    current: UserModelTabStop,
    backwards: bool,
    update_visible: bool,
) -> Option<UserModelTabStop> {
    const WITH_UPDATE: [UserModelTabStop; 5] = [
        UserModelTabStop::Scope,
        UserModelTabStop::Learn,
        UserModelTabStop::Suggest,
        UserModelTabStop::Update,
        UserModelTabStop::Beliefs,
    ];
    const WITHOUT_UPDATE: [UserModelTabStop; 4] = [
        UserModelTabStop::Scope,
        UserModelTabStop::Learn,
        UserModelTabStop::Suggest,
        UserModelTabStop::Beliefs,
    ];
    if current == UserModelTabStop::Update && !update_visible {
        return Some(if backwards {
            UserModelTabStop::Suggest
        } else {
            UserModelTabStop::Beliefs
        });
    }
    let stops = if update_visible {
        &WITH_UPDATE[..]
    } else {
        &WITHOUT_UPDATE[..]
    };
    let current_index = stops.iter().position(|stop| *stop == current)?;
    let next_index = if backwards {
        current_index.checked_sub(1)?
    } else {
        current_index.checked_add(1)?
    };
    stops.get(next_index).copied()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BeliefEscapeTarget {
    Correction,
    ForgetConfirmation,
    EvidenceExpansion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ForgetConfirmationKeyAction {
    Confirm,
    Cancel,
    Ignore,
}

pub(super) fn forget_confirmation_key_action(key: &str) -> ForgetConfirmationKeyAction {
    match key {
        "enter" => ForgetConfirmationKeyAction::Confirm,
        "escape" => ForgetConfirmationKeyAction::Cancel,
        _ => ForgetConfirmationKeyAction::Ignore,
    }
}

pub(super) fn choice_count_label(count: usize) -> String {
    format!("{count} {}", choice_word(count))
}

pub(super) fn choice_word(count: usize) -> &'static str {
    if count == 1 { "choice" } else { "choices" }
}

pub(super) fn forget_scope_copy(
    bundle: Option<&crate::shell::runtime_data::user_model::UserModelBundle>,
    source: hull_core::ModelSourceId,
) -> String {
    let Some(bundle) = bundle else {
        return "Hull removes the choices it learned from this source. The original file stays unchanged.".to_owned();
    };
    let source_record = bundle
        .sources
        .sources
        .iter()
        .find(|item| item.id() == source);
    let Some(source_record) = source_record else {
        return "Hull removes the choices it learned from this source. The original file stays unchanged.".to_owned();
    };
    let path = source_record.revision().path.as_str();
    if bundle.evidence.next.is_some() {
        format!("Hull removes the choices learned from {path}. The original file stays unchanged.")
    } else {
        let count = bundle
            .evidence
            .episodes
            .iter()
            .filter(|episode| episode.source() == source)
            .count();
        format!(
            "Removes {} from {path}. The original file stays unchanged.",
            choice_count_label(count)
        )
    }
}

pub(super) fn belief_escape_target(correcting: bool, forgetting: bool) -> BeliefEscapeTarget {
    if correcting {
        BeliefEscapeTarget::Correction
    } else if forgetting {
        BeliefEscapeTarget::ForgetConfirmation
    } else {
        BeliefEscapeTarget::EvidenceExpansion
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CorrectionKeyChord {
    Plain,
    Platform,
    OtherModified,
}

pub(super) fn correction_key_chord(event: &gpui::KeyDownEvent) -> CorrectionKeyChord {
    let modifiers = &event.keystroke.modifiers;
    if modifiers.shift || modifiers.control || modifiers.alt || modifiers.function {
        CorrectionKeyChord::OtherModified
    } else if modifiers.platform {
        CorrectionKeyChord::Platform
    } else {
        CorrectionKeyChord::Plain
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CorrectionKeyAction {
    Save,
    Cancel,
    Ignore,
}

pub(super) fn correction_key_action(
    key: &str,
    is_held: bool,
    chord: CorrectionKeyChord,
    focused_input: bool,
) -> CorrectionKeyAction {
    if is_held {
        return CorrectionKeyAction::Ignore;
    }
    match key {
        "escape" => CorrectionKeyAction::Cancel,
        "enter" if focused_input && chord != CorrectionKeyChord::OtherModified => {
            CorrectionKeyAction::Save
        }
        _ => CorrectionKeyAction::Ignore,
    }
}

pub(super) fn toggle_selected_belief_expansion(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
    expanded: Option<&BeliefRowId>,
) -> Option<BeliefRowId> {
    let row = selected_belief_action(rows, selected)?;
    (expanded != Some(row)).then(|| row.clone())
}

pub(super) fn toggle_belief_evidence_visibility(
    current: Option<&BeliefRowId>,
    row: &BeliefRowId,
) -> Option<BeliefRowId> {
    (current != Some(row)).then(|| row.clone())
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct BeliefRowId {
    pub(super) dimension: ModelDimension,
    pub(super) condition: String,
    pub(super) belief: String,
    pub(super) supporting: Vec<hull_core::EvidenceEpisodeId>,
    pub(super) counterexamples: Vec<hull_core::EvidenceEpisodeId>,
}

impl BeliefRowId {
    pub(super) fn from_belief(belief: &hull_core::ConditionalBelief) -> Self {
        Self {
            dimension: belief.dimension(),
            condition: belief.condition().to_owned(),
            belief: belief.belief().to_owned(),
            supporting: belief.supporting().to_vec(),
            counterexamples: belief.counterexamples().to_vec(),
        }
    }

    pub(super) fn primary_evidence(&self) -> Option<hull_core::EvidenceEpisodeId> {
        self.supporting
            .first()
            .or_else(|| self.counterexamples.first())
            .copied()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct CorrectionTarget {
    pub(super) episode: hull_core::EvidenceEpisodeId,
    pub(super) belief_row: Option<BeliefRowId>,
}

pub(super) fn correction_form_belongs_to_belief(
    target: Option<&CorrectionTarget>,
    row: &BeliefRowId,
) -> bool {
    target.is_some_and(|target| target.belief_row.as_ref() == Some(row))
}

pub(super) fn schedule_list_focus_restore<V: 'static>(
    focus: FocusHandle,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
}

impl std::fmt::Debug for BeliefRowId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BeliefRowId")
            .field("dimension", &self.dimension)
            .field("condition", &"[REDACTED]")
            .field("belief", &"[REDACTED]")
            .field(
                "evidence_count",
                &(self.supporting.len() + self.counterexamples.len()),
            )
            .finish()
    }
}

pub(super) fn dimension_name(dimension: ModelDimension) -> &'static str {
    match dimension {
        ModelDimension::Priorities => "Priorities",
        ModelDimension::Tradeoffs => "Trade-offs",
        ModelDimension::Risk => "Risk",
        ModelDimension::Taste => "Taste",
        ModelDimension::Communication => "Voice",
    }
}

pub(super) fn belief_element_id(kind: &str, dimension: ModelDimension, index: usize) -> String {
    format!("{kind}-{}-{index}", dimension_name(dimension))
}

pub(super) fn selected_belief_action<'a>(
    rows: &'a [BeliefRowId],
    selected: Option<&BeliefRowId>,
) -> Option<&'a BeliefRowId> {
    selected
        .and_then(|selected| rows.iter().find(|row| *row == selected))
        .or_else(|| rows.first())
}

pub(super) fn selected_belief_forget_evidence(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
) -> Option<hull_core::EvidenceEpisodeId> {
    selected_belief_action(rows, selected).and_then(BeliefRowId::primary_evidence)
}

pub(super) fn selected_belief_source(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
    episodes: &[EvidenceEpisode],
) -> Option<hull_core::ModelSourceId> {
    let episode_id = selected_belief_forget_evidence(rows, selected)?;
    episodes
        .iter()
        .find(|episode| episode.id() == episode_id)
        .map(EvidenceEpisode::source)
}

pub(super) fn move_belief_selection(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
    backwards: bool,
) -> BeliefRowId {
    // With nothing selected the first step lands on the first row in either
    // direction, matching the focus ring that already marks that row. The
    // caller only steps a non-empty list.
    let delta = match (selected, backwards) {
        (None, _) => 0,
        (Some(_), true) => -1,
        (Some(_), false) => 1,
    };
    let current = selected.and_then(|selected| rows.iter().position(|row| row == selected));
    let next = crate::list_nav::step_clamped(Some(current.unwrap_or(0)), rows.len(), delta)
        .unwrap_or_default();
    rows[next].clone()
}

pub(super) fn primary_evidence_for_row(
    beliefs: &[hull_core::ConditionalBelief],
    row_id: &BeliefRowId,
) -> Option<hull_core::EvidenceEpisodeId> {
    beliefs
        .iter()
        .find(|belief| BeliefRowId::from_belief(belief) == *row_id)
        .and_then(|_| row_id.primary_evidence())
}
