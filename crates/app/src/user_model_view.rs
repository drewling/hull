use gpui::{
    Animation, AnimationExt, Context, Entity, FocusHandle, Focusable, FontWeight, Render, Task,
    Window, div, prelude::*, px,
};
use gpui_component::IconName;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::scroll::ScrollableElement;
use gpui_component::switch::Switch;
use gpui_component::{Disableable, Selectable, Sizable, h_flex};
use hull_core::{
    Actor, CommandId, EvidenceEpisode, EvidenceEpisodeInput, EvidenceTrust, LearningControls,
    ModelDimension, ModelScope,
};
use hull_runtime::CorrectUserModelEvidenceInput;
use std::fmt::Write as _;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UserModelTabStop {
    Scope,
    Learn,
    Suggest,
    Update,
    Beliefs,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum UserModelActivity {
    #[default]
    Idle,
    Mutating,
    Updating,
}

impl UserModelActivity {
    fn is_busy(self) -> bool {
        self != Self::Idle
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UpdateKeyAction {
    Activate,
    Ignore,
}

fn update_key_action(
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
enum UpdateReadiness {
    Loading,
    Ready,
    MissingRoute,
}

fn update_disabled_reason(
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

fn next_user_model_tab_stop(
    current: UserModelTabStop,
    backwards: bool,
) -> Option<UserModelTabStop> {
    let stops = [
        UserModelTabStop::Scope,
        UserModelTabStop::Learn,
        UserModelTabStop::Suggest,
        UserModelTabStop::Update,
        UserModelTabStop::Beliefs,
    ];
    let current_index = stops.iter().position(|stop| *stop == current)?;
    let next_index = if backwards {
        current_index.checked_sub(1)?
    } else {
        current_index.checked_add(1)?
    };
    stops.get(next_index).copied()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BeliefEscapeTarget {
    Correction,
    ForgetConfirmation,
    EvidenceExpansion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ForgetConfirmationKeyAction {
    Confirm,
    Cancel,
    Ignore,
}

fn forget_confirmation_key_action(key: &str) -> ForgetConfirmationKeyAction {
    match key {
        "enter" => ForgetConfirmationKeyAction::Confirm,
        "escape" => ForgetConfirmationKeyAction::Cancel,
        _ => ForgetConfirmationKeyAction::Ignore,
    }
}

fn choice_count_label(count: usize) -> String {
    format!("{count} {}", choice_word(count))
}

fn choice_word(count: usize) -> &'static str {
    if count == 1 { "choice" } else { "choices" }
}

fn forget_scope_copy(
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

fn belief_escape_target(correcting: bool, forgetting: bool) -> BeliefEscapeTarget {
    if correcting {
        BeliefEscapeTarget::Correction
    } else if forgetting {
        BeliefEscapeTarget::ForgetConfirmation
    } else {
        BeliefEscapeTarget::EvidenceExpansion
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CorrectionKeyChord {
    Plain,
    Platform,
    OtherModified,
}

fn correction_key_chord(event: &gpui::KeyDownEvent) -> CorrectionKeyChord {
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
enum CorrectionKeyAction {
    Save,
    Cancel,
    Ignore,
}

fn correction_key_action(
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

fn toggle_selected_belief_expansion(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
    expanded: Option<&BeliefRowId>,
) -> Option<BeliefRowId> {
    let row = selected_belief_action(rows, selected)?;
    (expanded != Some(row)).then(|| row.clone())
}

#[derive(Clone, Eq, PartialEq)]
struct BeliefRowId {
    dimension: ModelDimension,
    condition: String,
    belief: String,
    supporting: Vec<hull_core::EvidenceEpisodeId>,
    counterexamples: Vec<hull_core::EvidenceEpisodeId>,
}

impl BeliefRowId {
    fn from_belief(belief: &hull_core::ConditionalBelief) -> Self {
        Self {
            dimension: belief.dimension(),
            condition: belief.condition().to_owned(),
            belief: belief.belief().to_owned(),
            supporting: belief.supporting().to_vec(),
            counterexamples: belief.counterexamples().to_vec(),
        }
    }

    fn primary_evidence(&self) -> Option<hull_core::EvidenceEpisodeId> {
        self.supporting
            .first()
            .or_else(|| self.counterexamples.first())
            .copied()
    }
}

#[derive(Clone, Eq, PartialEq)]
struct CorrectionTarget {
    episode: hull_core::EvidenceEpisodeId,
    belief_row: Option<BeliefRowId>,
}

fn correction_form_belongs_to_belief(target: Option<&CorrectionTarget>, row: &BeliefRowId) -> bool {
    target.is_some_and(|target| target.belief_row.as_ref() == Some(row))
}

fn schedule_list_focus_restore<V: 'static>(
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

use crate::{
    shell::runtime_data::{ProjectSelection, RuntimeProjectData, user_model::UserModelBundle},
    theme::{
        BODY_SIZE, CONTROL_RADIUS, LABEL_SIZE, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE,
        PROJECT_HOME_MAX_WIDTH, SURFACE_RADIUS, Theme, spacing,
    },
};

/// Lets native captures show the failed Update now notice without dispatching a provider request.
#[cfg(debug_assertions)]
fn user_model_update_error_capture_fixture() -> bool {
    std::env::var_os("HULL_USER_MODEL_CAPTURE_UPDATE_ERROR").is_some_and(|value| value == "1")
}

#[cfg(not(debug_assertions))]
fn user_model_update_error_capture_fixture() -> bool {
    false
}

#[cfg(debug_assertions)]
fn user_model_error_capture_fixture() -> bool {
    std::env::var_os("HULL_USER_MODEL_CAPTURE_ERROR").is_some_and(|value| value == "1")
}

#[cfg(not(debug_assertions))]
fn user_model_error_capture_fixture() -> bool {
    false
}

pub(crate) struct UserModelView {
    data: RuntimeProjectData,
    selection: ProjectSelection,
    scope: ModelScope,
    bundle: Option<UserModelBundle>,
    loading: bool,
    failed: bool,
    notice: Option<String>,
    notice_is_error: bool,
    notice_revision: u64,
    notice_fading_revision: Option<u64>,
    expanded: Option<hull_core::EvidenceEpisodeId>,
    correcting: Option<CorrectionTarget>,
    pending_list_focus_restore: Option<FocusHandle>,
    forgetting: Option<hull_core::ModelSourceId>,
    activity: UserModelActivity,
    correction_input: Entity<InputState>,
    why_input: Entity<InputState>,
    _correction_subscription: gpui::Subscription,
    _why_subscription: gpui::Subscription,
    load_task: Option<Task<()>>,
    list_focus: FocusHandle,
    scope_focus: FocusHandle,
    learn_focus: FocusHandle,
    suggest_focus: FocusHandle,
    update_focus: FocusHandle,
    expanded_belief: Option<BeliefRowId>,
    show_all_evidence: Option<BeliefRowId>,
    selected_belief: Option<BeliefRowId>,
}

impl UserModelView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = ModelScope::Project(data.project());
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let correction_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("What should Hull know instead?"));
        let why_input = cx.new(|cx| InputState::new(window, cx).placeholder("Why? (optional)"));
        let correction_subscription = cx.subscribe(&correction_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let why_subscription = cx.subscribe(&why_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut view = Self {
            data,
            selection,
            scope,
            bundle: None,
            loading: false,
            failed: false,
            notice: None,
            notice_is_error: false,
            notice_revision: 0,
            notice_fading_revision: None,
            expanded: None,
            expanded_belief: None,
            show_all_evidence: None,
            correcting: None,
            pending_list_focus_restore: None,
            forgetting: None,
            activity: UserModelActivity::Idle,
            correction_input,
            why_input,
            _correction_subscription: correction_subscription,
            _why_subscription: why_subscription,
            load_task: None,
            list_focus: cx.focus_handle(),
            scope_focus: cx.focus_handle(),
            learn_focus: cx.focus_handle(),
            suggest_focus: cx.focus_handle(),
            update_focus: cx.focus_handle(),
            selected_belief: None,
        };
        view.reload(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() == data.project() {
            return;
        }
        self.data = data;
        self.scope = ModelScope::Project(self.data.project());
        self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.bundle = None;
        self.expanded = None;
        self.expanded_belief = None;
        self.show_all_evidence = None;
        self.selected_belief = None;
        self.correcting = None;
        self.activity = UserModelActivity::Idle;
        self.reload(cx);
    }

    pub(crate) fn focus_scope(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.scope_focus.focus(window, cx);
    }

    pub(crate) fn focus_tab_stop(
        &self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = if self.list_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Beliefs)
        } else if self.update_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Update)
        } else if self.suggest_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Suggest)
        } else if self.learn_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Learn)
        } else if self.scope_focus.contains_focused(window, cx) {
            Some(UserModelTabStop::Scope)
        } else {
            None
        };
        let Some(current) = current else {
            return false;
        };
        let Some(next) = next_user_model_tab_stop(current, backwards) else {
            return false;
        };
        let next_focus = match next {
            UserModelTabStop::Scope => &self.scope_focus,
            UserModelTabStop::Learn => &self.learn_focus,
            UserModelTabStop::Suggest => &self.suggest_focus,
            UserModelTabStop::Update => &self.update_focus,
            UserModelTabStop::Beliefs => &self.list_focus,
        };
        next_focus.focus(window, cx);
        cx.notify();
        true
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.selection = selection;
        if user_model_error_capture_fixture() {
            self.loading = false;
            self.failed = true;
            self.bundle = None;
            cx.notify();
            return;
        }
        let scope = self.scope.clone();
        let data = self.data.clone();
        self.loading = true;
        self.failed = false;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = data.load_user_model(selection, scope).await;
            let _ = this.update(cx, |this, cx| {
                if outcome.selection != this.selection {
                    return;
                }
                this.loading = false;
                this.failed = outcome.result.is_err();
                if let Ok(bundle) = outcome.result {
                    this.bundle = Some(bundle);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_scope(&mut self, cx: &mut Context<Self>) {
        self.scope = match self.scope {
            ModelScope::Project(_) => ModelScope::OwnerGlobal,
            ModelScope::OwnerGlobal => ModelScope::Project(self.data.project()),
        };
        self.selection = ProjectSelection::new(self.data.project(), CommandId::new());
        self.bundle = None;
        self.expanded = None;
        self.expanded_belief = None;
        self.show_all_evidence = None;
        self.selected_belief = None;
        self.correcting = None;
        self.activity = UserModelActivity::Idle;
        self.reload(cx);
    }

    fn toggle_control(&mut self, learning: bool, cx: &mut Context<Self>) {
        let Some(bundle) = &self.bundle else {
            return;
        };
        if self.activity.is_busy() {
            return;
        }
        let snapshot = &bundle.snapshot;
        let controls = snapshot.controls;
        let next = if learning {
            LearningControls::new(!controls.learn_enabled(), controls.use_enabled())
        } else {
            LearningControls::new(controls.learn_enabled(), !controls.use_enabled())
        };
        let data = self.data.clone();
        let model = snapshot.model;
        let scope = self.scope.clone();
        let selection = self.selection;
        let state = snapshot.state_revision;
        self.activity = UserModelActivity::Mutating;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .set_user_model_controls(model, scope, state, next)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.result.is_err() {
                    this.notice_is_error = false;
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn can_update_user_model(&self) -> bool {
        if self.activity.is_busy() || !matches!(self.scope, ModelScope::Project(_)) {
            return false;
        }
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return false;
        };
        if !user_model_update_error_capture_fixture()
            && self
                .data
                .default_route_presentation()
                .disabled_reason
                .is_some()
        {
            return false;
        }
        snapshot.controls.learn_enabled() && snapshot.controls.use_enabled()
    }

    fn update_reason(&self) -> Option<&'static str> {
        let has_route = user_model_update_error_capture_fixture()
            || self
                .data
                .default_route_presentation()
                .disabled_reason
                .is_none();
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return update_disabled_reason(
                self.activity,
                &self.scope,
                false,
                false,
                UpdateReadiness::Loading,
            );
        };
        update_disabled_reason(
            self.activity,
            &self.scope,
            snapshot.controls.learn_enabled(),
            snapshot.controls.use_enabled(),
            if has_route {
                UpdateReadiness::Ready
            } else {
                UpdateReadiness::MissingRoute
            },
        )
    }

    fn handle_update_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if update_key_action(
            event.keystroke.key.as_str(),
            event.is_held,
            correction_key_chord(event),
            !self.can_update_user_model(),
        ) == UpdateKeyAction::Activate
        {
            window.prevent_default();
            cx.stop_propagation();
            self.update_user_model(cx);
        }
    }

    fn update_user_model(&mut self, cx: &mut Context<Self>) {
        if !self.can_update_user_model() {
            return;
        }
        let Some(snapshot) = self.bundle.as_ref().map(|bundle| &bundle.snapshot) else {
            return;
        };
        let model = snapshot.model;
        let expected_state = snapshot.state_revision;
        let scope = self.scope.clone();
        let selection = self.selection;
        let data = self.data.clone();
        self.activity = UserModelActivity::Updating;
        self.notice = None;
        self.notice_is_error = false;
        cx.notify();
        if user_model_update_error_capture_fixture() {
            self.activity = UserModelActivity::Idle;
            self.notice_is_error = true;
            self.notice = Some(
                "The rebuild task could not finish. Check the project, then try Update now again."
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let outcome = data.update_user_model(model, scope, expected_state).await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                this.notice_is_error = outcome.result.is_err();
                this.notice = Some(match outcome.result {
                    Ok(_) => "Updated. Hull will use this from now on.".to_owned(),
                    Err(error) if outcome.task.is_some() => {
                        format!("The rebuild task could not finish. {error} Check the project, then try Update now again.")
                    }
                    Err(error) if error.contains("Check that the project is available") => error,
                    Err(error) => format!("{error} Check the project, then try Update now again."),
                });
                this.reload(cx);
            });
        })
        .detach();
    }

    fn save_correction(
        &mut self,
        episode_id: hull_core::EvidenceEpisodeId,
        cx: &mut Context<Self>,
    ) {
        if self.activity.is_busy() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let Some(original) = bundle
            .evidence
            .episodes
            .iter()
            .find(|episode| episode.id() == episode_id)
            .cloned()
        else {
            return;
        };
        let Some(source) = bundle
            .sources
            .sources
            .iter()
            .find(|source| source.id() == original.source())
            .cloned()
        else {
            self.notice_is_error = false;
            self.notice = Some("This choice's source is no longer available.".into());
            cx.notify();
            return;
        };
        let correction = self.correction_input.read(cx).value().to_string();
        if correction.trim().is_empty() {
            return;
        }
        let why = self.why_input.read(cx).value().to_string();
        let now = hull_core::Timestamp::now();
        let Ok(episode) = EvidenceEpisode::new(EvidenceEpisodeInput {
            id: hull_core::EvidenceEpisodeId::new(),
            source: source.id(),
            source_revision: source.revision().clone(),
            origin_event: None,
            dedup_key: format!("correction-{}", CommandId::new()),
            scope: self.scope.clone(),
            actor: Actor::User,
            trust: EvidenceTrust::ExplicitUser,
            situation: original.situation().to_owned(),
            options: original.options().to_vec(),
            selection_or_correction: correction,
            rationale: (!why.trim().is_empty()).then_some(why),
            supersedes: Some(original.id()),
            occurred_at: Some(now),
            recorded_at: now,
        }) else {
            self.notice_is_error = false;
            self.notice = Some("That correction is too long. Shorten it and try again.".into());
            cx.notify();
            return;
        };
        let input = CorrectUserModelEvidenceInput {
            command_id: CommandId::new(),
            model: bundle.snapshot.model,
            scope: self.scope.clone(),
            expected_state: bundle.snapshot.state_revision,
            source,
            episode,
        };
        let data = self.data.clone();
        let selection = self.selection;
        self.activity = UserModelActivity::Mutating;
        cx.spawn(async move |this, cx| {
            let outcome = data.correct_user_model(input).await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.result.is_ok() {
                    this.show_saved_notice(cx);
                    this.correcting = None;
                    this.pending_list_focus_restore = Some(this.list_focus.clone());
                } else {
                    this.notice_is_error = false;
                    this.notice = Some(
                        "Could not save this correction. Your text is still here. Try again."
                            .into(),
                    );
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn show_saved_notice(&mut self, cx: &mut Context<Self>) {
        self.notice_is_error = false;
        self.notice = Some("Saved. Hull will use it from the next update.".into());
        self.notice_revision = self.notice_revision.wrapping_add(1);
        self.notice_fading_revision = None;
        let notice_revision = self.notice_revision;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_revision != notice_revision
                    || this.notice.as_deref()
                        != Some("Saved. Hull will use it from the next update.")
                {
                    return;
                }
                this.notice_fading_revision = Some(notice_revision);
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_revision == notice_revision
                    && this.notice_fading_revision == Some(notice_revision)
                {
                    this.notice = None;
                    this.notice_is_error = false;
                    this.notice_fading_revision = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn begin_correction(
        &mut self,
        episode: hull_core::EvidenceEpisodeId,
        belief_row: Option<BeliefRowId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_list_focus_restore = None;
        self.correcting = Some(CorrectionTarget {
            episode,
            belief_row: belief_row.clone(),
        });
        self.expanded = Some(episode);
        self.expanded_belief.clone_from(&belief_row);
        if let Some(row) = belief_row {
            self.selected_belief = Some(row);
        }
        self.correction_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.why_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.correction_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn cancel_correction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.correcting.take().is_some() {
            schedule_list_focus_restore(self.list_focus.clone(), window, cx);
            cx.notify();
        }
    }

    fn confirm_forget(&mut self, source: hull_core::ModelSourceId, cx: &mut Context<Self>) {
        if self.activity.is_busy() {
            return;
        }
        let Some(bundle) = &self.bundle else {
            return;
        };
        let data = self.data.clone();
        let scope = self.scope.clone();
        let model = bundle.snapshot.model;
        let selection = self.selection;
        let state = bundle.snapshot.state_revision;
        self.activity = UserModelActivity::Mutating;
        self.forgetting = None;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .forget_user_model_source(model, scope, state, source)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.activity = UserModelActivity::Idle;
                if outcome.result.is_err() {
                    this.notice_is_error = false;
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn belief_rows(&self) -> Vec<BeliefRowId> {
        self.bundle
            .as_ref()
            .and_then(|bundle| bundle.snapshot.active_revision.as_ref())
            .map(|revision| {
                [
                    ModelDimension::Priorities,
                    ModelDimension::Tradeoffs,
                    ModelDimension::Risk,
                    ModelDimension::Taste,
                    ModelDimension::Communication,
                ]
                .into_iter()
                .flat_map(|dimension| {
                    revision
                        .beliefs()
                        .iter()
                        .filter(move |belief| belief.dimension() == dimension)
                        .map(BeliefRowId::from_belief)
                })
                .collect()
            })
            .unwrap_or_default()
    }

    fn handle_belief_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.is_held
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
            || self
                .correction_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self.why_input.read(cx).focus_handle(cx).is_focused(window)
            || !self.list_focus.is_focused(window)
        {
            return;
        }
        let beliefs = self.belief_rows();
        let key = event.keystroke.key.to_ascii_lowercase();
        if let Some(source) = self.forgetting {
            window.prevent_default();
            match forget_confirmation_key_action(key.as_str()) {
                ForgetConfirmationKeyAction::Confirm => self.confirm_forget(source, cx),
                ForgetConfirmationKeyAction::Cancel => {
                    self.forgetting = None;
                    cx.notify();
                }
                ForgetConfirmationKeyAction::Ignore => {}
            }
            return;
        }
        if beliefs.is_empty() {
            return;
        }
        match key.as_str() {
            "j" | "down" => {
                self.selected_belief = Some(move_belief_selection(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    false,
                ));
            }
            "k" | "up" => {
                self.selected_belief = Some(move_belief_selection(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    true,
                ));
            }
            "enter" | "space" => {
                self.expanded_belief = toggle_selected_belief_expansion(
                    &beliefs,
                    self.selected_belief.as_ref(),
                    self.expanded_belief.as_ref(),
                );
                self.show_all_evidence = None;
            }
            "e" | "c" => {
                if let Some(row) =
                    selected_belief_action(&beliefs, self.selected_belief.as_ref()).cloned()
                    && let Some(id) = row.primary_evidence()
                {
                    self.begin_correction(id, Some(row), window, cx);
                }
            }
            "f" => {
                self.forgetting = self.bundle.as_ref().and_then(|bundle| {
                    selected_belief_source(
                        &beliefs,
                        self.selected_belief.as_ref(),
                        &bundle.evidence.episodes,
                    )
                });
            }
            "escape" => {
                match belief_escape_target(self.correcting.is_some(), self.forgetting.is_some()) {
                    BeliefEscapeTarget::Correction => self.cancel_correction(window, cx),
                    BeliefEscapeTarget::ForgetConfirmation => self.forgetting = None,
                    BeliefEscapeTarget::EvidenceExpansion => {
                        self.expanded = None;
                        self.expanded_belief = None;
                        self.show_all_evidence = None;
                    }
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.notify();
    }

    fn handle_correction_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused_input = self
            .correction_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self.why_input.read(cx).focus_handle(cx).is_focused(window);
        let action = correction_key_action(
            event.keystroke.key.as_str(),
            event.is_held,
            correction_key_chord(event),
            focused_input,
        );
        if action == CorrectionKeyAction::Ignore {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        match action {
            CorrectionKeyAction::Save => {
                if let Some(episode_id) = self.correcting.as_ref().map(|target| target.episode) {
                    self.save_correction(episode_id, cx);
                }
            }
            CorrectionKeyAction::Cancel => self.cancel_correction(window, cx),
            CorrectionKeyAction::Ignore => {}
        }
    }
}

fn dimension_name(dimension: ModelDimension) -> &'static str {
    match dimension {
        ModelDimension::Priorities => "Priorities",
        ModelDimension::Tradeoffs => "Trade-offs",
        ModelDimension::Risk => "Risk",
        ModelDimension::Taste => "Taste",
        ModelDimension::Communication => "Voice",
    }
}

fn belief_element_id(kind: &str, dimension: ModelDimension, index: usize) -> String {
    format!("{kind}-{}-{index}", dimension_name(dimension))
}

fn selected_belief_action<'a>(
    rows: &'a [BeliefRowId],
    selected: Option<&BeliefRowId>,
) -> Option<&'a BeliefRowId> {
    selected
        .and_then(|selected| rows.iter().find(|row| *row == selected))
        .or_else(|| rows.first())
}

fn selected_belief_forget_evidence(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
) -> Option<hull_core::EvidenceEpisodeId> {
    selected_belief_action(rows, selected).and_then(BeliefRowId::primary_evidence)
}

fn selected_belief_source(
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

fn move_belief_selection(
    rows: &[BeliefRowId],
    selected: Option<&BeliefRowId>,
    backwards: bool,
) -> BeliefRowId {
    let Some(selected) = selected else {
        return rows[0].clone();
    };
    let current = rows.iter().position(|row| row == selected).unwrap_or(0);
    let next = if backwards {
        current.saturating_sub(1)
    } else {
        current.saturating_add(1).min(rows.len() - 1)
    };
    rows[next].clone()
}

fn primary_evidence_for_row(
    beliefs: &[hull_core::ConditionalBelief],
    row_id: &BeliefRowId,
) -> Option<hull_core::EvidenceEpisodeId> {
    beliefs
        .iter()
        .find(|belief| BeliefRowId::from_belief(belief) == *row_id)
        .and_then(|_| row_id.primary_evidence())
}

impl Render for UserModelView {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(focus) = self.pending_list_focus_restore.take() {
            schedule_list_focus_restore(focus, window, cx);
        }
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let bundle = self.bundle.as_ref();
        let weak = cx.entity().downgrade();
        let mut page = div()
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if event.keystroke.key == "tab"
                    && !event.is_held
                    && !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                    && !modifiers.function
                    && view.focus_tab_stop(modifiers.shift, window, cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .overflow_y_scrollbar()
            .bg(theme.bg)
            .text_color(theme.text);
        let mut content = div()
            .w_full()
            .max_w(px(PROJECT_HOME_MAX_WIDTH))
            .mx_auto()
            .px(px(spacing::XL))
            .pt(px(spacing::XL))
            .pb(px(spacing::XL))
            .flex()
            .flex_col()
            .gap(px(spacing::LG));
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(self.data.project_name().to_owned())
                        .child("›"),
                )
                .child(
                    div()
                        .text_size(px(PAGE_TITLE_SIZE))
                        .line_height(px(PAGE_TITLE_LINE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("What Hull has learned"),
                )
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("How you decide, learned from your answers and corrections. Hull uses it to suggest Inbox answers. Fix anything that is wrong."),
                ),
        );
        let project_scope = matches!(self.scope, ModelScope::Project(_));
        let compact = window.bounds().size.width < px(1024.);
        let snapshot = bundle.map(|bundle| &bundle.snapshot);
        let learning = snapshot.is_some_and(|snapshot| snapshot.controls.learn_enabled());
        let use_model = snapshot.is_some_and(|snapshot| snapshot.controls.use_enabled());
        let update_reason = self.update_reason();
        let update_disabled = self.activity.is_busy() || update_reason.is_some();
        let update_tooltip =
            update_reason.unwrap_or("Rebuild the project model from active sources.");
        let updated = snapshot
            .and_then(|snapshot| snapshot.active_revision.as_ref())
            .map(|revision| {
                revision
                    .committed_at()
                    .as_utc()
                    .with_timezone(&chrono::Local)
                    .format("%b %-d, %-I:%M %p")
                    .to_string()
            });
        let new_choices = bundle.map_or(0, |bundle| {
            let Some(revision) = bundle.snapshot.active_revision.as_ref() else {
                return 0;
            };
            bundle
                .evidence
                .episodes
                .iter()
                .filter(|episode| episode.recorded_at().as_utc() > revision.committed_at().as_utc())
                .count()
        });
        let choice_summary = if self.failed && bundle.is_none() {
            "Choices unavailable".to_owned()
        } else if let Some(bundle) = bundle {
            if bundle.evidence.next.is_some() {
                format!(
                    "{}+ {}",
                    bundle.evidence.episodes.len(),
                    choice_word(bundle.evidence.episodes.len())
                )
            } else {
                choice_count_label(bundle.evidence.episodes.len())
            }
        } else {
            "Loading choices".to_owned()
        };
        let choice_summary = updated.as_ref().map_or(choice_summary.clone(), |updated| {
            format!("{choice_summary} · Updated {updated}")
        });
        let scope_weak = weak.clone();
        let learn_weak = weak.clone();
        let use_weak = weak.clone();
        let update_weak = weak.clone();
        let control_bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(spacing::SM))
            .when(compact, |this| {
                this.flex_col().items_stretch().justify_start()
            })
            .border_b_1()
            .border_color(theme.border)
            .pb(px(spacing::SM))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(2.))
                            .p(px(2.))
                            .border_1()
                            .border_color(theme.border)
                            .rounded(px(CONTROL_RADIUS))
                            .bg(theme.surface)
                            .track_focus(&self.scope_focus)
                            .tab_stop(true)
                            .when(self.scope_focus.is_focused(window), |this| {
                                this.border_color(theme.focus)
                            })
                            .on_key_down(cx.listener(
                                |view, event: &gpui::KeyDownEvent, window, cx| {
                                    let next_scope = match event.keystroke.key.as_str() {
                                        "left" if matches!(view.scope, ModelScope::OwnerGlobal) => {
                                            Some(ModelScope::Project(view.data.project()))
                                        }
                                        "right" if matches!(view.scope, ModelScope::Project(_)) => {
                                            Some(ModelScope::OwnerGlobal)
                                        }
                                        _ => None,
                                    };
                                    if let Some(scope) = next_scope {
                                        view.scope = scope;
                                        view.selection = ProjectSelection::new(
                                            view.data.project(),
                                            CommandId::new(),
                                        );
                                        view.bundle = None;
                                        view.expanded = None;
                                        view.correcting = None;
                                        view.reload(cx);
                                        window.prevent_default();
                                    }
                                },
                            ))
                            .child(
                                Button::new("user-model-scope-project")
                                    .label("This project")
                                    .small()
                                    .selected(project_scope)
                                    .tab_stop(false)
                                    .on_click(move |_, _, cx| {
                                        let _ = scope_weak.update(cx, |view, cx| {
                                            if !matches!(view.scope, ModelScope::Project(_)) {
                                                view.toggle_scope(cx);
                                            }
                                        });
                                    }),
                            )
                            .child(
                                Button::new("user-model-scope-everywhere")
                                    .label("Everywhere")
                                    .small()
                                    .selected(!project_scope)
                                    .tab_stop(false)
                                    .on_click({
                                        let weak = weak.clone();
                                        move |_, _, cx| {
                                            let _ = weak.update(cx, |view, cx| {
                                                if matches!(view.scope, ModelScope::Project(_)) {
                                                    view.toggle_scope(cx);
                                                }
                                            });
                                        }
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(spacing::XS))
                            .child(
                                div()
                                    .track_focus(&self.learn_focus)
                                    .tab_stop(true)
                                    .when(self.learn_focus.is_focused(window), |this| {
                                        this.rounded(px(CONTROL_RADIUS))
                                            .border_1()
                                            .border_color(theme.focus)
                                    })
                                    .child(
                                        Switch::new("user-model-learn")
                                            .checked(learning)
                                            .disabled(self.activity.is_busy() || snapshot.is_none())
                                            .tab_stop(false)
                                            .label("Learn")
                                            .on_change(move |_, _, cx| {
                                                let _ = learn_weak.update(cx, |view, cx| {
                                                    view.toggle_control(true, cx);
                                                });
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .track_focus(&self.suggest_focus)
                                    .tab_stop(true)
                                    .when(self.suggest_focus.is_focused(window), |this| {
                                        this.rounded(px(CONTROL_RADIUS))
                                            .border_1()
                                            .border_color(theme.focus)
                                    })
                                    .child(
                                        Switch::new("user-model-suggest")
                                            .checked(use_model)
                                            .disabled(self.activity.is_busy() || snapshot.is_none())
                                            .tab_stop(false)
                                            .label("Suggest answers")
                                            .on_change(move |_, _, cx| {
                                                let _ = use_weak.update(cx, |view, cx| {
                                                    view.toggle_control(false, cx);
                                                });
                                            }),
                                    ),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(choice_summary)
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(spacing::SM))
                            .child(
                                div()
                                    .track_focus(&self.update_focus)
                                    .tab_stop(true)
                                    .rounded(px(CONTROL_RADIUS))
                                    .border_1()
                                    .border_color(if self.update_focus.is_focused(window) {
                                        theme.focus
                                    } else {
                                        gpui::rgba(0x0000_0000)
                                    })
                                    .on_key_down(cx.listener(
                                        |view, event: &gpui::KeyDownEvent, window, cx| {
                                            view.handle_update_key(event, window, cx);
                                        },
                                    ))
                                    .child(
                                        Button::new("user-model-update")
                                            .label("Update now")
                                            .small()
                                            .outline()
                                            .tab_stop(false)
                                            .disabled(update_disabled)
                                            .loading(self.activity == UserModelActivity::Updating)
                                            .tooltip(update_tooltip)
                                            .on_click(move |_, _, cx| {
                                                let _ = update_weak.update(cx, |view, cx| {
                                                    view.update_user_model(cx);
                                                });
                                            }),
                                    ),
                            )
                            .when_some(update_reason, gpui::prelude::ParentElement::child),
                    ),
            );
        content = content.child(control_bar);
        let notice_element = div()
            .w_full()
            .min_h(px(META_SIZE + spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(if self.notice_is_error {
                theme.status_error
            } else {
                theme.text_muted
            });
        let notice_element = if let Some(notice) = &self.notice {
            let notice_element = notice_element.child(notice.clone());
            if self.notice_fading_revision == Some(self.notice_revision) {
                notice_element
                    .with_animation(
                        format!("user-model-saved-notice-{}", self.notice_revision),
                        Animation::new(Duration::from_millis(240)),
                        |element, delta| element.opacity(1.0 - delta),
                    )
                    .into_any_element()
            } else {
                notice_element.into_any_element()
            }
        } else {
            notice_element.into_any_element()
        };
        content = content.child(notice_element);
        if snapshot.is_some_and(|snapshot| !snapshot.controls.learn_enabled()) {
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Learning is off. Hull keeps what it learned but won't add to it."),
            );
        }
        if new_choices > 0 {
            content = content.child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(div().size(px(6.)).rounded_full().bg(theme.status_waiting))
                    .child(format!(
                        "{} new {} since the last update.",
                        if bundle.is_some_and(|bundle| bundle.evidence.next.is_some()) {
                            format!("{new_choices}+")
                        } else {
                            new_choices.to_string()
                        },
                        if new_choices == 1 {
                            "choice"
                        } else {
                            "choices"
                        }
                    )),
            );
        }
        if let Some(source) = self.forgetting {
            let cancel_weak = weak.clone();
            let confirm_weak = weak.clone();
            content = content.child(
                div()
                    .w_full()
                    .p(px(spacing::SM))
                    .border_1()
                    .border_color(theme.border_strong)
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.raised)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Forget this source?"),
                    )
                    .child(
                        div()
                            .py(px(spacing::XS))
                            .text_color(theme.text_muted)
                            .child(forget_scope_copy(bundle, source)),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(spacing::XS))
                            .child(
                                Button::new("cancel-forget-source")
                                    .label("Cancel")
                                    .small()
                                    .ghost()
                                    .disabled(self.activity.is_busy())
                                    .on_click(move |_, _, cx| {
                                        let _ = cancel_weak.update(cx, |view, cx| {
                                            view.forgetting = None;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .child(
                                Button::new("confirm-forget-source")
                                    .label("Forget")
                                    .small()
                                    .disabled(self.activity.is_busy())
                                    .on_click(move |_, _, cx| {
                                        let _ = confirm_weak.update(cx, |view, cx| {
                                            view.confirm_forget(source, cx);
                                        });
                                    }),
                            ),
                    ),
            );
        }
        if self.loading && bundle.is_none() {
            content = content.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading what Hull has learned…"),
            );
        } else if self.failed && bundle.is_none() {
            let retry = weak.clone();
            content = content.child(
                h_flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child("Couldn't load what Hull has learned.")
                    .child(
                        Button::new("user-model-retry")
                            .label("Retry")
                            .small()
                            .on_click(move |_, _, cx| {
                                let _ = retry.update(cx, UserModelView::reload);
                            }),
                    ),
            );
        } else if let Some(bundle) = bundle {
            if bundle.snapshot.active_revision.is_none() {
                content = content.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(spacing::MD))
                        .p(px(spacing::MD))
                        .rounded(px(SURFACE_RADIUS))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.raised)
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(BODY_SIZE))
                                .text_color(theme.text_muted)
                                .child("Hull has not learned anything yet. Answer a few questions in the Inbox."),
                        )
                        .child(
                            Button::new("user-model-go-to-inbox")
                                .label("Go to Inbox")
                                .small()
                                .outline()
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(crate::decisions_view::ShowInbox), cx);
                                }),
                        ),
                );
            } else {
                if let Some(revision) = bundle.snapshot.active_revision.as_ref() {
                    let mut belief_list = div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::LG))
                        .track_focus(&self.list_focus)
                        .tab_stop(true)
                        .capture_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                this.handle_correction_key(event, window, cx);
                            },
                        ))
                        .on_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                this.handle_belief_key(event, window, cx);
                            },
                        ));
                    let first_belief_id = [
                        ModelDimension::Priorities,
                        ModelDimension::Tradeoffs,
                        ModelDimension::Risk,
                        ModelDimension::Taste,
                        ModelDimension::Communication,
                    ]
                    .into_iter()
                    .flat_map(|dimension| {
                        revision
                            .beliefs()
                            .iter()
                            .filter(move |belief| belief.dimension() == dimension)
                    })
                    .next()
                    .map(BeliefRowId::from_belief);
                    let focused_belief_id =
                        self.selected_belief.as_ref().or(first_belief_id.as_ref());
                    for dimension in [
                        ModelDimension::Priorities,
                        ModelDimension::Tradeoffs,
                        ModelDimension::Risk,
                        ModelDimension::Taste,
                        ModelDimension::Communication,
                    ] {
                        let beliefs = revision
                            .beliefs()
                            .iter()
                            .filter(|belief| belief.dimension() == dimension)
                            .collect::<Vec<_>>();
                        let mut rows = div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .border_1()
                            .border_color(theme.border)
                            .rounded(px(SURFACE_RADIUS))
                            .overflow_hidden();
                        if self.list_focus.is_focused(window)
                            && focused_belief_id.is_some_and(|id| id.dimension == dimension)
                        {
                            rows = rows.border_color(theme.focus);
                        }
                        if beliefs.is_empty() {
                            rows = rows.child(
                                div()
                                    .w_full()
                                    .px(px(spacing::SM))
                                    .py(px(spacing::SM))
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
                                    .child("Not enough choices yet. Hull learns this as you answer and correct."),
                            );
                        }
                        for (belief_index, belief) in beliefs.into_iter().enumerate() {
                            let row_id = BeliefRowId::from_belief(belief);
                            let belief_text = belief.belief().to_owned();
                            let condition = belief.condition().to_owned();
                            let evidence_ids = belief
                                .supporting()
                                .iter()
                                .chain(belief.counterexamples())
                                .copied()
                                .collect::<Vec<_>>();
                            let expanded = self.expanded_belief.as_ref() == Some(&row_id);
                            let evidence_details =
                                |ids: &[hull_core::EvidenceEpisodeId], against: bool| {
                                    let mut episodes = bundle
                                        .evidence
                                        .episodes
                                        .iter()
                                        .filter(|episode| ids.contains(&episode.id()))
                                        .collect::<Vec<_>>();
                                    episodes.sort_by_key(|episode| {
                                        matches!(episode.trust(), EvidenceTrust::AgentInference)
                                    });
                                    episodes
                                        .into_iter()
                                        .map(|episode| {
                                            let inferred = matches!(
                                                episode.trust(),
                                                EvidenceTrust::AgentInference
                                            );
                                            let trust = match episode.trust() {
                                                EvidenceTrust::ExplicitUser => "You said",
                                                EvidenceTrust::ObservedUserChoice => "You chose",
                                                EvidenceTrust::ImportedAttributed => "Imported",
                                                EvidenceTrust::AgentInference => "Hull inferred",
                                            };
                                            let date = episode
                                                .recorded_at()
                                                .as_utc()
                                                .with_timezone(&chrono::Local)
                                                .format("%b %-d")
                                                .to_string();
                                            let direction =
                                                if against { "Against · " } else { "" };
                                            let primary = format!(
                                                "{direction}{trust} · {date}: {}",
                                                episode.selection_or_correction()
                                            );
                                            let mut secondary = episode.situation().to_owned();
                                            if let Some(rationale) = episode.rationale() {
                                                let _ = write!(secondary, " · Why: {rationale}");
                                            }
                                            (inferred, primary, secondary)
                                        })
                                        .collect::<Vec<_>>()
                                };
                            let mut all_details = evidence_details(belief.supporting(), false);
                            all_details.extend(evidence_details(belief.counterexamples(), true));
                            let detail_count = all_details.len();
                            let show_all = self.show_all_evidence.as_ref() == Some(&row_id);
                            let visible_details = if show_all {
                                detail_count
                            } else {
                                detail_count.min(3)
                            };
                            let first_episode = belief
                                .supporting()
                                .first()
                                .or_else(|| belief.counterexamples().first())
                                .copied();
                            let first_source = first_episode.and_then(|id| {
                                bundle
                                    .evidence
                                    .episodes
                                    .iter()
                                    .find(|episode| episode.id() == id)
                                    .map(EvidenceEpisode::source)
                            });
                            let row_weak = weak.clone();
                            let edit_weak = weak.clone();
                            let menu_row_id = row_id.clone();
                            let remove_weak = weak.clone();
                            let selected = self.selected_belief.as_ref() == Some(&row_id);
                            let busy = self.activity.is_busy();
                            let mut row = div().w_full().flex().flex_col().gap(px(spacing::XS)).px(px(spacing::SM)).py(px(spacing::SM))
                                .when(belief_index > 0, |this| this.border_t_1().border_color(theme.border))
                                .hover(|style| style.bg(theme.hover))
                                .when(selected, |this| this.bg(theme.selected))
                                .child(h_flex().w_full().items_center().justify_between().gap(px(spacing::SM))
                                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(spacing::XS)).child(div().text_size(px(BODY_SIZE)).child(belief_text)).child(div().text_size(px(META_SIZE)).text_color(theme.text_muted).child(condition)))
                                    .child(h_flex().items_center().gap(px(spacing::XS)).text_size(px(META_SIZE)).text_color(theme.text_muted)
                                        .child(div().px(px(spacing::XS)).py(px(2.)).rounded(px(CONTROL_RADIUS)).bg(theme.surface).child(match belief.uncertainty() { hull_core::BeliefUncertainty::Supported => "Supported", hull_core::BeliefUncertainty::Tentative => "Tentative" }))
                                        .child(choice_count_label(evidence_ids.len()))
                                        .child(Button::new(belief_element_id("belief-actions", dimension, belief_index)).icon(IconName::Ellipsis).small().ghost().tooltip("Belief actions").accessibility_label("Belief actions").tab_stop(false).dropdown_menu(move |menu, _, _| {
                                            menu.item(PopupMenuItem::new(if expanded { "Hide evidence" } else { "Show evidence" }).on_click({ let row_id = menu_row_id.clone(); let handler = row_weak.clone(); move |_, _, cx| { let _ = handler.update(cx, |view, cx| { view.expanded_belief = if view.expanded_belief.as_ref() == Some(&row_id) { None } else { Some(row_id.clone()) }; view.show_all_evidence = None; cx.notify(); }); } }))
                                                .item(PopupMenuItem::new("Correct belief").disabled(first_episode.is_none() || busy).on_click({ let row_id = menu_row_id.clone(); let handler = edit_weak.clone(); move |_, window, cx| { let _ = handler.update(cx, |view, cx| { let id = view.bundle.as_ref().and_then(|bundle| bundle.snapshot.active_revision.as_ref()).and_then(|revision| primary_evidence_for_row(revision.beliefs(), &row_id)); if let Some(id) = id { view.begin_correction(id, Some(row_id.clone()), window, cx); } }); } }))
                                                .item(PopupMenuItem::new("Forget source").disabled(first_episode.is_none() || busy).on_click({ let handler = remove_weak.clone(); move |_, _, cx| { let _ = handler.update(cx, |view, cx| { if let Some(source) = first_source { view.forgetting = Some(source); cx.notify(); } }); } }))
                                        }))))
                                .child(div().id(belief_element_id("belief-expansion", dimension, belief_index)).when(expanded, |this| {
                                    if all_details.is_empty() {
                                        this.child(div().pl(px(spacing::LG)).text_size(px(META_SIZE)).text_color(theme.text_muted).child("The referenced choices are outside the loaded evidence page."))
                                    } else {
                                        let mut expansion = this.pl(px(spacing::SM)).flex().flex_col().gap(px(spacing::XS));
                                        for (inferred, primary, secondary) in all_details.into_iter().take(visible_details) {
                                            expansion = expansion.child(
                                                div().flex().flex_col().gap(px(spacing::XXXS))
                                                    .child(div().text_size(px(META_SIZE)).text_color(theme.text).truncate().child(primary))
                                                    .child(div().text_size(px(META_SIZE)).text_color(if inferred { theme.text_faint } else { theme.text_muted }).truncate().child(secondary)),
                                            );
                                        }
                                        if detail_count > 3 && !show_all {
                                            let handler = weak.clone();
                                            let row_id = row_id.clone();
                                            expansion = expansion.child(
                                                h_flex().w_full().justify_start().child(
                                                Button::new(belief_element_id("belief-show-all", dimension, belief_index))
                                                    .label(format!("Show all {detail_count}"))
                                                    .small()
                                                    .text()
                                                    .text_color(theme.text_muted).on_click(move |_, _, cx| {
                                                        let _ = handler.update(cx, |view, cx| {
                                                            view.show_all_evidence = Some(row_id.clone());
                                                            cx.notify();
                                                        });
                                                    })),
                                            );
                                        }
                                        expansion
                                    }
                                }));
                            if let Some(episode_id) = row_id.primary_evidence().filter(|_| {
                                correction_form_belongs_to_belief(self.correcting.as_ref(), &row_id)
                            }) {
                                let cancel_weak = weak.clone();
                                let save_weak = weak.clone();
                                row = row.child(
                                    div()
                                        .pl(px(spacing::LG))
                                        .flex()
                                        .flex_col()
                                        .gap(px(spacing::XS))
                                        .child(Input::new(&self.correction_input).w_full())
                                        .child(
                                            div()
                                                .text_size(px(META_SIZE))
                                                .text_color(theme.text_muted)
                                                .child("Press Enter or ⌘+Enter to save."),
                                        )
                                        .child(Input::new(&self.why_input).w_full())
                                        .child(
                                            h_flex()
                                                .justify_end()
                                                .gap(px(spacing::XS))
                                                .child(
                                                    Button::new("cancel-belief-correction")
                                                        .label("Cancel")
                                                        .small()
                                                        .ghost()
                                                        .disabled(self.activity.is_busy())
                                                        .on_click(move |_, window, cx| {
                                                            let _ = cancel_weak.update(
                                                                cx,
                                                                |view, cx| {
                                                                    view.cancel_correction(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("save-belief-correction")
                                                        .label("Save correction")
                                                        .small()
                                                        .disabled(
                                                            self.activity.is_busy()
                                                                || self
                                                                    .correction_input
                                                                    .read(cx)
                                                                    .value()
                                                                    .trim()
                                                                    .is_empty(),
                                                        )
                                                        .on_click(move |_, _window, cx| {
                                                            let _ =
                                                                save_weak.update(cx, |view, cx| {
                                                                    view.save_correction(
                                                                        episode_id, cx,
                                                                    );
                                                                });
                                                        }),
                                                ),
                                        ),
                                );
                            }
                            rows = rows.child(row);
                        }
                        belief_list = belief_list.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XS))
                                .child(
                                    div()
                                        .text_size(px(LABEL_SIZE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(dimension_name(dimension)),
                                )
                                .child(rows),
                        );
                    }
                    content = content.child(belief_list);
                }
                if !bundle.evidence.episodes.is_empty() {
                    content = content.child(
                        div()
                            .pt(px(spacing::SM))
                            .text_size(px(LABEL_SIZE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Answers and sources"),
                    );
                }
                let superseded = bundle
                    .evidence
                    .episodes
                    .iter()
                    .filter_map(EvidenceEpisode::supersedes)
                    .collect::<std::collections::HashSet<_>>();
                for episode in &bundle.evidence.episodes {
                    let id = episode.id();
                    let episode_text = episode.selection_or_correction().to_owned();
                    let trust = if episode.supersedes().is_some() {
                        "You corrected"
                    } else {
                        match episode.trust() {
                            EvidenceTrust::ExplicitUser => "You said",
                            EvidenceTrust::ObservedUserChoice => "You chose",
                            EvidenceTrust::ImportedAttributed => "Imported",
                            EvidenceTrust::AgentInference => "Hull inferred",
                        }
                    };
                    let source = episode.source();
                    let date = episode
                        .recorded_at()
                        .as_utc()
                        .with_timezone(&chrono::Local)
                        .format("%b %-d")
                        .to_string();
                    let correcting = self
                        .correcting
                        .as_ref()
                        .is_some_and(|target| target.episode == id && target.belief_row.is_none());
                    let expanded = self.expanded == Some(id);
                    let expand_weak = weak.clone();
                    let correct_weak = weak.clone();
                    let save_weak = weak.clone();
                    let forget_weak = weak.clone();
                    let mut evidence_row = div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XS))
                        .px(px(spacing::SM))
                        .py(px(spacing::XS))
                        .hover(|style| style.bg(theme.hover))
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(spacing::SM))
                                .child(
                                    div()
                                        .flex_1()
                                        .when(superseded.contains(&id), gpui::Styled::line_through)
                                        .child(
                                            Button::new(format!("episode-{id}"))
                                                .label(format!("{trust}: {episode_text}"))
                                                .small()
                                                .ghost()
                                                .w_full()
                                                .on_click(move |_, _, cx| {
                                                    let _ = expand_weak.update(cx, |view, cx| {
                                                        view.expanded =
                                                            if expanded { None } else { Some(id) };
                                                        cx.notify();
                                                    });
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(META_SIZE))
                                        .text_color(theme.text_faint)
                                        .child(date),
                                )
                                .child(
                                    Button::new(format!("correct-{id}"))
                                        .label("Correct")
                                        .small()
                                        .ghost()
                                        .disabled(self.activity.is_busy())
                                        .on_click(move |_, window, cx| {
                                            let _ = correct_weak.update(cx, |view, cx| {
                                                view.begin_correction(id, None, window, cx);
                                            });
                                        }),
                                )
                                .child(
                                    Button::new(format!("forget-{id}"))
                                        .label("Forget source")
                                        .small()
                                        .ghost()
                                        .disabled(self.activity.is_busy())
                                        .on_click(move |_, _, cx| {
                                            let _ = forget_weak.update(cx, |view, cx| {
                                                view.forgetting = Some(source);
                                                cx.notify();
                                            });
                                        }),
                                ),
                        );
                    if expanded {
                        let source_label = bundle
                            .sources
                            .sources
                            .iter()
                            .find(|item| item.id() == source)
                            .map_or_else(
                                || "Source unavailable".to_owned(),
                                |item| item.revision().path.as_str().to_owned(),
                            );
                        evidence_row = evidence_row.child(
                            div()
                                .pl(px(spacing::LG))
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XS))
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(episode.situation().to_owned())
                                .when(!episode.options().is_empty(), |this| {
                                    this.child(format!(
                                        "Options: {}",
                                        episode.options().join(" · ")
                                    ))
                                })
                                .when_some(
                                    episode.rationale().map(str::to_owned),
                                    |this, rationale| this.child(format!("Why: {rationale}")),
                                )
                                .child(format!("Source: {source_label}"))
                                .when(episode.supersedes().is_some(), |this| {
                                    this.child(
                                        div().text_color(theme.status_running).child("Learned"),
                                    )
                                }),
                        );
                    }
                    if correcting {
                        evidence_row = evidence_row.child(
                            div()
                                .pl(px(spacing::LG))
                                .flex()
                                .flex_col()
                                .gap(px(spacing::XS))
                                .child(Input::new(&self.correction_input).w_full())
                                .child(
                                    div()
                                        .text_size(px(META_SIZE))
                                        .text_color(theme.text_muted)
                                        .child("Press Enter or ⌘+Enter to save."),
                                )
                                .child(Input::new(&self.why_input).w_full())
                                .child(
                                    h_flex()
                                        .justify_end()
                                        .gap(px(spacing::XS))
                                        .child(
                                            Button::new("cancel-correction")
                                                .label("Cancel")
                                                .small()
                                                .ghost()
                                                .disabled(self.activity.is_busy())
                                                .on_click({
                                                    let weak = weak.clone();
                                                    move |_, window, cx| {
                                                        let _ = weak.update(cx, |view, cx| {
                                                            view.cancel_correction(window, cx);
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new("save-correction")
                                                .label("Save correction")
                                                .small()
                                                .disabled(
                                                    self.activity.is_busy()
                                                        || self
                                                            .correction_input
                                                            .read(cx)
                                                            .value()
                                                            .trim()
                                                            .is_empty(),
                                                )
                                                .on_click(move |_, _, cx| {
                                                    let _ = save_weak.update(cx, |view, cx| {
                                                        view.save_correction(id, cx);
                                                    });
                                                }),
                                        ),
                                ),
                        );
                    }
                    content = content.child(evidence_row);
                }
            }
        }
        page = page.child(content);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BeliefEscapeTarget, BeliefRowId, CorrectionKeyAction, CorrectionKeyChord, CorrectionTarget,
        ForgetConfirmationKeyAction, ModelDimension, ModelScope, UpdateKeyAction, UpdateReadiness,
        UserModelActivity, UserModelTabStop, belief_element_id, belief_escape_target,
        choice_count_label, correction_form_belongs_to_belief, correction_key_action,
        correction_key_chord, forget_confirmation_key_action, move_belief_selection,
        next_user_model_tab_stop, schedule_list_focus_restore, selected_belief_action,
        selected_belief_forget_evidence, toggle_selected_belief_expansion, update_disabled_reason,
        update_key_action,
    };
    use gpui::{FocusHandle, IntoElement, Render, Window, div, prelude::*};
    use std::collections::HashSet;

    struct UpdateKeyHarness {
        before: FocusHandle,
        update: FocusHandle,
        after: FocusHandle,
        enabled: bool,
        activations: usize,
    }

    impl Render for UpdateKeyHarness {
        fn render(
            &mut self,
            _window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .key_context("UpdateKeyHarness")
                .tab_group()
                .tab_stop(false)
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    let modifiers = event.keystroke.modifiers;
                    if event.keystroke.key != "tab"
                        || event.is_held
                        || modifiers.control
                        || modifiers.alt
                        || modifiers.platform
                        || modifiers.function
                    {
                        return;
                    }
                    let stops = [&this.before, &this.update, &this.after];
                    let Some(current) = stops.iter().position(|focus| focus.is_focused(window))
                    else {
                        return;
                    };
                    let next = if modifiers.shift {
                        (current + stops.len() - 1) % stops.len()
                    } else {
                        (current + 1) % stops.len()
                    };
                    stops[next].focus(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .track_focus(&self.before)
                        .tab_stop(true)
                        .child("Before"),
                )
                .child(
                    div()
                        .track_focus(&self.update)
                        .tab_stop(true)
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            if update_key_action(
                                event.keystroke.key.as_str(),
                                event.is_held,
                                correction_key_chord(event),
                                !this.enabled,
                            ) == UpdateKeyAction::Activate
                            {
                                this.activations += 1;
                                window.prevent_default();
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child("Update"),
                )
                .child(div().track_focus(&self.after).tab_stop(true).child("After"))
        }
    }

    fn update_key_harness(
        window: &mut Window,
        cx: &mut gpui::Context<UpdateKeyHarness>,
        enabled: bool,
    ) -> UpdateKeyHarness {
        let before = cx.focus_handle().tab_stop(true);
        let update = cx.focus_handle().tab_stop(true);
        let after = cx.focus_handle().tab_stop(true);
        before.focus(window, cx);
        UpdateKeyHarness {
            before,
            update,
            after,
            enabled,
            activations: 0,
        }
    }

    struct CorrectionFocusHarness {
        list_focus: gpui::FocusHandle,
        correction_focus: gpui::FocusHandle,
        correction_open: bool,
        pending_list_focus_restore: Option<gpui::FocusHandle>,
    }

    impl Render for CorrectionFocusHarness {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            if let Some(focus) = self.pending_list_focus_restore.take() {
                schedule_list_focus_restore(focus, window, cx);
            }
            div()
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    let action = correction_key_action(
                        event.keystroke.key.as_str(),
                        event.is_held,
                        correction_key_chord(event),
                        this.correction_focus.is_focused(window),
                    );
                    if action == CorrectionKeyAction::Ignore {
                        return;
                    }
                    this.correction_open = false;
                    this.pending_list_focus_restore = Some(this.list_focus.clone());
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(
                    div()
                        .track_focus(&self.list_focus)
                        .tab_stop(true)
                        .child("Beliefs"),
                )
                .when(self.correction_open, |element| {
                    element.child(
                        div()
                            .track_focus(&self.correction_focus)
                            .tab_stop(true)
                            .child("Correction"),
                    )
                })
        }
    }

    fn correction_focus_harness(
        window: &mut gpui::Window,
        cx: &mut gpui::Context<CorrectionFocusHarness>,
    ) -> CorrectionFocusHarness {
        let list_focus = cx.focus_handle().tab_stop(true);
        let correction_focus = cx.focus_handle().tab_stop(true);
        correction_focus.focus(window, cx);
        CorrectionFocusHarness {
            list_focus,
            correction_focus,
            correction_open: true,
            pending_list_focus_restore: None,
        }
    }

    #[test]
    fn update_key_action_only_accepts_unmodified_enter_and_space_when_enabled() {
        for key in ["enter", "space"] {
            assert_eq!(
                update_key_action(key, false, CorrectionKeyChord::Plain, false),
                UpdateKeyAction::Activate
            );
        }
        assert_eq!(
            update_key_action("enter", false, CorrectionKeyChord::Platform, false),
            UpdateKeyAction::Ignore
        );
        assert_eq!(
            update_key_action("space", true, CorrectionKeyChord::Plain, false),
            UpdateKeyAction::Ignore
        );
        assert_eq!(
            update_key_action("enter", false, CorrectionKeyChord::Plain, true),
            UpdateKeyAction::Ignore
        );
    }

    #[test]
    fn disabled_update_reason_is_specific_to_scope_controls_and_route() {
        assert_eq!(
            update_disabled_reason(
                UserModelActivity::Idle,
                &ModelScope::OwnerGlobal,
                true,
                true,
                UpdateReadiness::Ready,
            ),
            Some("Switch to This project to rebuild the model.")
        );
        assert_eq!(
            update_disabled_reason(
                UserModelActivity::Idle,
                &ModelScope::Project(hull_core::ProjectId::new()),
                false,
                true,
                UpdateReadiness::Ready,
            ),
            Some("Turn on Learn to rebuild your model.")
        );
        assert_eq!(
            update_disabled_reason(
                UserModelActivity::Idle,
                &ModelScope::Project(hull_core::ProjectId::new()),
                true,
                false,
                UpdateReadiness::Ready,
            ),
            Some("Turn on Suggest answers to rebuild your model.")
        );
        assert_eq!(
            update_disabled_reason(
                UserModelActivity::Idle,
                &ModelScope::Project(hull_core::ProjectId::new()),
                true,
                true,
                UpdateReadiness::MissingRoute,
            ),
            Some("Connect or sign in to a provider to rebuild your model.")
        );
        assert_eq!(
            update_disabled_reason(
                UserModelActivity::Updating,
                &ModelScope::Project(hull_core::ProjectId::new()),
                true,
                true,
                UpdateReadiness::Ready,
            ),
            None
        );
    }

    #[gpui::test]
    fn update_is_in_tab_order_and_enter_or_space_activates_only_when_enabled(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        test_cx.update(|cx| {
            cx.bind_keys([
                gpui::KeyBinding::new("tab", gpui::NoAction, Some("UpdateKeyHarness")),
                gpui::KeyBinding::new("shift-tab", gpui::NoAction, Some("UpdateKeyHarness")),
            ]);
        });
        let (harness, window) =
            test_cx.add_window_view(|window, cx| update_key_harness(window, cx, true));
        let stops = window.update(|_, cx| {
            let harness = harness.read(cx);
            vec![
                ("Before", harness.before.clone()),
                ("Update", harness.update.clone()),
                ("After", harness.after.clone()),
            ]
        });
        crate::focus_test_support::assert_tab_cycle(window, &stops, 0);
        window.update(|window, cx| {
            let focus = harness.read(cx).update.clone();
            focus.focus(window, cx);
        });
        window.simulate_keystrokes("enter");
        window.simulate_keystrokes("space");
        window.run_until_parked();
        assert_eq!(window.update(|_, cx| harness.read(cx).activations), 2);

        let (disabled, disabled_window) =
            test_cx.add_window_view(|window, cx| update_key_harness(window, cx, false));
        disabled_window.update(|window, cx| {
            let focus = disabled.read(cx).update.clone();
            focus.focus(window, cx);
        });
        disabled_window.simulate_keystrokes("enter");
        disabled_window.simulate_keystrokes("space");
        disabled_window.run_until_parked();
        assert_eq!(
            disabled_window.update(|_, cx| disabled.read(cx).activations),
            0
        );
    }

    #[test]
    fn repeated_beliefs_have_distinct_accessibility_element_ids() {
        let rows = [
            (ModelDimension::Priorities, 0),
            (ModelDimension::Priorities, 1),
            (ModelDimension::Tradeoffs, 0),
        ];
        let mut ids = HashSet::new();

        for (dimension, index) in rows {
            for kind in ["belief-expand", "belief-edit", "belief-expansion"] {
                assert!(ids.insert(belief_element_id(kind, dimension, index)));
            }
        }
    }

    #[test]
    fn choice_count_labels_use_singular_for_one_and_plural_otherwise() {
        assert_eq!(choice_count_label(1), "1 choice");
        assert_eq!(choice_count_label(0), "0 choices");
        assert_eq!(choice_count_label(2), "2 choices");
    }

    #[test]
    fn user_model_tab_order_runs_forward_and_back_across_controls_and_beliefs() {
        let forward = [
            UserModelTabStop::Scope,
            UserModelTabStop::Learn,
            UserModelTabStop::Suggest,
            UserModelTabStop::Update,
            UserModelTabStop::Beliefs,
        ];
        for pair in forward.windows(2) {
            assert_eq!(next_user_model_tab_stop(pair[0], false), Some(pair[1]));
        }
        assert_eq!(
            next_user_model_tab_stop(UserModelTabStop::Beliefs, false),
            None
        );

        for pair in forward.windows(2).rev() {
            assert_eq!(next_user_model_tab_stop(pair[1], true), Some(pair[0]));
        }
        assert_eq!(
            next_user_model_tab_stop(UserModelTabStop::Scope, true),
            None
        );
    }

    #[test]
    fn escape_closes_the_most_local_user_model_editor_first() {
        assert_eq!(
            belief_escape_target(true, true),
            BeliefEscapeTarget::Correction
        );
        assert_eq!(
            belief_escape_target(false, true),
            BeliefEscapeTarget::ForgetConfirmation
        );
        assert_eq!(
            belief_escape_target(false, false),
            BeliefEscapeTarget::EvidenceExpansion
        );
    }

    #[test]
    fn correction_key_actions_preserve_escape_and_focus_behavior() {
        assert_eq!(
            correction_key_action("escape", false, CorrectionKeyChord::Plain, false),
            CorrectionKeyAction::Cancel
        );
        assert_eq!(
            correction_key_action("escape", true, CorrectionKeyChord::Plain, true),
            CorrectionKeyAction::Ignore
        );
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::Plain, true),
            CorrectionKeyAction::Save
        );
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::Platform, true),
            CorrectionKeyAction::Save
        );
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::OtherModified, true),
            CorrectionKeyAction::Ignore
        );
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::Plain, false),
            CorrectionKeyAction::Ignore
        );
    }

    #[test]
    fn enter_and_command_enter_save_while_shift_enter_remains_unhandled() {
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::Plain, true),
            CorrectionKeyAction::Save
        );
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::Platform, true),
            CorrectionKeyAction::Save
        );
        assert_eq!(
            correction_key_action("enter", false, CorrectionKeyChord::OtherModified, true),
            CorrectionKeyAction::Ignore
        );
    }

    #[test]
    fn correction_form_is_owned_by_one_belief_when_rows_share_evidence() {
        let shared_episode = hull_core::EvidenceEpisodeId::new();
        let first = BeliefRowId {
            dimension: ModelDimension::Priorities,
            condition: "when planning".into(),
            belief: "ship a small slice".into(),
            supporting: vec![shared_episode],
            counterexamples: Vec::new(),
        };
        let second = BeliefRowId {
            dimension: ModelDimension::Priorities,
            condition: "when reviewing".into(),
            belief: "keep changes verifiable".into(),
            supporting: vec![shared_episode],
            counterexamples: Vec::new(),
        };
        let target = CorrectionTarget {
            episode: shared_episode,
            belief_row: Some(first.clone()),
        };

        assert!(correction_form_belongs_to_belief(Some(&target), &first));
        assert!(!correction_form_belongs_to_belief(Some(&target), &second));
        assert!(!correction_form_belongs_to_belief(
            Some(&CorrectionTarget {
                episode: shared_episode,
                belief_row: None,
            }),
            &first,
        ));
    }

    #[gpui::test]
    fn closing_correction_restores_focus_to_the_belief_list(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(correction_focus_harness);
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        window.update(|window, cx| {
            assert_eq!(window.simulate_next_frame(cx), 1);
        });
        window.update(|window, cx| {
            let harness = harness.read(cx);
            assert!(!harness.correction_open);
            assert!(harness.list_focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn saving_correction_restores_focus_to_the_belief_list(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(correction_focus_harness);
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        window.update(|window, cx| {
            assert_eq!(window.simulate_next_frame(cx), 1);
        });
        window.update(|window, cx| {
            let harness = harness.read(cx);
            assert!(!harness.correction_open);
            assert!(harness.list_focus.is_focused(window));
        });
    }

    #[test]
    fn forget_targets_the_selected_belief_and_confirmation_keys_are_explicit() {
        let rows = (0..3)
            .map(|_| {
                let evidence = hull_core::EvidenceEpisodeId::new();
                BeliefRowId {
                    dimension: ModelDimension::Priorities,
                    condition: "condition".into(),
                    belief: evidence.to_string(),
                    supporting: vec![evidence],
                    counterexamples: Vec::new(),
                }
            })
            .collect::<Vec<_>>();
        let selected = move_belief_selection(&rows, None, false);
        let selected = move_belief_selection(&rows, Some(&selected), false);

        assert_eq!(
            selected_belief_forget_evidence(&rows, Some(&selected)),
            rows[1].primary_evidence()
        );
        assert_eq!(
            forget_confirmation_key_action("enter"),
            ForgetConfirmationKeyAction::Confirm
        );
        assert_eq!(
            forget_confirmation_key_action("escape"),
            ForgetConfirmationKeyAction::Cancel
        );
        assert_eq!(
            forget_confirmation_key_action("f"),
            ForgetConfirmationKeyAction::Ignore
        );
    }

    #[test]
    fn enter_expands_and_collapses_the_selected_belief_not_the_first_row() {
        let rows = (0..3)
            .map(|_| {
                let evidence = hull_core::EvidenceEpisodeId::new();
                BeliefRowId {
                    dimension: ModelDimension::Priorities,
                    condition: "condition".into(),
                    belief: evidence.to_string(),
                    supporting: vec![evidence],
                    counterexamples: Vec::new(),
                }
            })
            .collect::<Vec<_>>();
        let selected = move_belief_selection(&rows, None, false);
        let selected = move_belief_selection(&rows, Some(&selected), false);
        let expanded = toggle_selected_belief_expansion(&rows, Some(&selected), None);
        assert_eq!(expanded, Some(rows[1].clone()));
        assert_eq!(
            toggle_selected_belief_expansion(&rows, Some(&selected), expanded.as_ref()),
            None
        );
    }

    #[test]
    fn keyboard_action_targets_the_second_selected_belief_identity() {
        let rows = (0..3)
            .map(|_| {
                let evidence = hull_core::EvidenceEpisodeId::new();
                BeliefRowId {
                    dimension: ModelDimension::Priorities,
                    condition: "condition".into(),
                    belief: evidence.to_string(),
                    supporting: vec![evidence],
                    counterexamples: Vec::new(),
                }
            })
            .collect::<Vec<_>>();

        let after_first_down = move_belief_selection(&rows, None, false);
        let after_second_down = move_belief_selection(&rows, Some(&after_first_down), false);
        let selected = selected_belief_action(&rows, Some(&after_second_down));

        assert_eq!(selected, Some(&rows[1]));
        assert_eq!(
            selected.and_then(BeliefRowId::primary_evidence),
            rows[1].primary_evidence()
        );
    }
}
