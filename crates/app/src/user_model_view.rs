use gpui::{
    Context, Entity, FocusHandle, Focusable, FontWeight, Render, Task, Window, div, prelude::*, px,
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
use hull_store::CorrectUserModelEvidenceInput;
use std::fmt::Write as _;

use crate::{
    shell::runtime_data::{ProjectSelection, RuntimeProjectData, user_model::UserModelBundle},
    theme::{
        BODY_SIZE, CONTROL_RADIUS, LABEL_SIZE, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE,
        PROJECT_HOME_MAX_WIDTH, Theme, spacing,
    },
};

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
    expanded: Option<hull_core::EvidenceEpisodeId>,
    correcting: Option<hull_core::EvidenceEpisodeId>,
    forgetting: Option<hull_core::ModelSourceId>,
    busy: bool,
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
    selected_belief: usize,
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
            expanded: None,
            correcting: None,
            forgetting: None,
            busy: false,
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
            selected_belief: 0,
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
        self.correcting = None;
        self.busy = false;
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
        let next = if backwards {
            if self.list_focus.contains_focused(window, cx) {
                Some(&self.update_focus)
            } else if self.update_focus.contains_focused(window, cx) {
                Some(&self.suggest_focus)
            } else if self.suggest_focus.contains_focused(window, cx) {
                Some(&self.learn_focus)
            } else if self.learn_focus.contains_focused(window, cx) {
                Some(&self.scope_focus)
            } else {
                None
            }
        } else if self.scope_focus.contains_focused(window, cx) {
            Some(&self.learn_focus)
        } else if self.learn_focus.contains_focused(window, cx) {
            Some(&self.suggest_focus)
        } else if self.suggest_focus.contains_focused(window, cx) {
            Some(&self.update_focus)
        } else if self.update_focus.contains_focused(window, cx) {
            Some(&self.list_focus)
        } else {
            None
        };
        if let Some(next) = next {
            next.focus(window, cx);
            cx.notify();
            true
        } else {
            false
        }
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
        self.correcting = None;
        self.busy = false;
        self.reload(cx);
    }

    fn toggle_control(&mut self, learning: bool, cx: &mut Context<Self>) {
        let Some(bundle) = &self.bundle else {
            return;
        };
        if self.busy {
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
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .set_user_model_controls(model, scope, state, next)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.busy = false;
                if outcome.result.is_err() {
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn save_correction(
        &mut self,
        episode_id: hull_core::EvidenceEpisodeId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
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
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let outcome = data.correct_user_model(input).await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.busy = false;
                if outcome.result.is_ok() {
                    this.notice = Some("Saved. Hull will use it from the next update.".into());
                    this.correcting = None;
                } else {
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

    fn begin_correction(
        &mut self,
        episode: hull_core::EvidenceEpisodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.correcting = Some(episode);
        self.expanded = Some(episode);
        self.correction_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.why_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        cx.notify();
    }

    fn confirm_forget(&mut self, source: hull_core::ModelSourceId, cx: &mut Context<Self>) {
        if self.busy {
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
        self.busy = true;
        self.forgetting = None;
        cx.spawn(async move |this, cx| {
            let outcome = data
                .forget_user_model_source(model, scope, state, source)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selection != selection {
                    return;
                }
                this.busy = false;
                if outcome.result.is_err() {
                    this.notice = Some("Changed elsewhere. Showing the latest.".into());
                }
                this.reload(cx);
            });
        })
        .detach();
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
        {
            return;
        }
        let beliefs = self
            .bundle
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
                })
                .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if beliefs.is_empty() {
            return;
        }
        let key = event.keystroke.key.to_ascii_lowercase();
        match key.as_str() {
            "j" | "down" => {
                self.selected_belief = (self.selected_belief + 1).min(beliefs.len() - 1);
            }
            "k" | "up" => self.selected_belief = self.selected_belief.saturating_sub(1),
            "enter" | "space" => {
                let belief = beliefs[self.selected_belief];
                let id = belief
                    .supporting()
                    .first()
                    .or_else(|| belief.counterexamples().first())
                    .copied();
                if let Some(id) = id {
                    self.expanded = if self.expanded == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                }
            }
            "e" | "c" => {
                let belief = beliefs[self.selected_belief];
                if let Some(id) = belief
                    .supporting()
                    .first()
                    .or_else(|| belief.counterexamples().first())
                    .copied()
                {
                    self.begin_correction(id, window, cx);
                }
            }
            "escape" => {
                if self.correcting.is_some() {
                    self.correcting = None;
                } else if self.forgetting.is_some() {
                    self.forgetting = None;
                } else {
                    self.expanded = None;
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.notify();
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

impl Render for UserModelView {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let bundle = self.bundle.as_ref();
        let weak = cx.entity().downgrade();
        let mut page = div()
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
                format!("{}+ choices", bundle.evidence.episodes.len())
            } else {
                format!("{} choices", bundle.evidence.episodes.len())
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
                                            .disabled(self.busy || snapshot.is_none())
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
                                            .disabled(self.busy || snapshot.is_none())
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
                        div()
                            .track_focus(&self.update_focus)
                            .tab_stop(true)
                            .when(self.update_focus.is_focused(window), |this| {
                                this.rounded(px(CONTROL_RADIUS))
                                    .border_1()
                                    .border_color(theme.focus)
                            })
                            .child(
                                Button::new("user-model-update")
                                    .label("Update now")
                                    .small()
                                    .outline()
                                    .tab_stop(false)
                                    .disabled(true)
                                    .tooltip("Rewriting the model is not available yet."),
                            ),
                    ),
            );
        content = content.child(control_bar);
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
                    .child(div().size(px(6.)).rounded(px(3.)).bg(theme.status_waiting))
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
        if let Some(notice) = &self.notice {
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(notice.clone()),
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
                        .rounded(px(CONTROL_RADIUS))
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
                        .when(self.list_focus.is_focused(window), |this| {
                            this.border_1()
                                .border_color(theme.focus)
                                .rounded(px(CONTROL_RADIUS))
                        })
                        .on_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                this.handle_belief_key(event, window, cx);
                            },
                        ));
                    let mut global_index = 0usize;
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
                            .rounded(px(CONTROL_RADIUS))
                            .overflow_hidden();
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
                            let row_index = global_index;
                            global_index += 1;
                            let belief_text = belief.belief().to_owned();
                            let condition = belief.condition().to_owned();
                            let evidence_ids = belief
                                .supporting()
                                .iter()
                                .chain(belief.counterexamples())
                                .copied()
                                .collect::<Vec<_>>();
                            let expanded = evidence_ids.iter().any(|id| self.expanded == Some(*id));
                            let evidence_details = |ids: &[hull_core::EvidenceEpisodeId]| {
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
                                        let mut detail = format!(
                                            "{trust} · {date}: {}\n{}",
                                            episode.selection_or_correction(),
                                            episode.situation()
                                        );
                                        if let Some(rationale) = episode.rationale() {
                                            let _ = write!(detail, "\nWhy: {rationale}");
                                        }
                                        (inferred, detail)
                                    })
                                    .collect::<Vec<_>>()
                            };
                            let supporting_details = evidence_details(belief.supporting());
                            let counterexample_details = evidence_details(belief.counterexamples());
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
                            let expand_ids = evidence_ids.clone();
                            let remove_weak = weak.clone();
                            let selected = self.selected_belief == row_index;
                            let busy = self.busy;
                            let row = div().w_full().flex().flex_col().gap(px(spacing::XS)).px(px(spacing::SM)).py(px(spacing::SM))
                                .when(belief_index > 0, |this| this.border_t_1().border_color(theme.border))
                                .hover(|style| style.bg(theme.hover))
                                .when(selected, |this| this.bg(theme.selected))
                                .child(h_flex().w_full().items_center().justify_between().gap(px(spacing::SM))
                                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(spacing::XS)).child(div().text_size(px(BODY_SIZE)).child(belief_text)).child(div().text_size(px(META_SIZE)).text_color(theme.text_muted).child(condition)))
                                    .child(h_flex().items_center().gap(px(spacing::XS)).text_size(px(META_SIZE)).text_color(theme.text_muted)
                                        .child(div().px(px(spacing::XS)).py(px(2.)).rounded(px(CONTROL_RADIUS)).bg(theme.raised).child(match belief.uncertainty() { hull_core::BeliefUncertainty::Supported => "Supported", hull_core::BeliefUncertainty::Tentative => "Tentative" }))
                                        .child(format!("{} choices", evidence_ids.len()))
                                        .child(Button::new(belief_element_id("belief-actions", dimension, belief_index)).icon(IconName::Ellipsis).small().ghost().tooltip("Belief actions").accessibility_label("Belief actions").tab_stop(false).dropdown_menu(move |menu, _, _| {
                                            menu.item(PopupMenuItem::new(if expanded { "Hide evidence" } else { "Show evidence" }).on_click({ let ids = expand_ids.clone(); let handler = row_weak.clone(); move |_, _, cx| { let _ = handler.update(cx, |view, cx| { view.expanded = if expanded { None } else { ids.first().copied() }; cx.notify(); }); } }))
                                                .item(PopupMenuItem::new("Correct belief").disabled(first_episode.is_none() || busy).on_click({ let handler = edit_weak.clone(); move |_, window, cx| { let _ = handler.update(cx, |view, cx| { if let Some(id) = first_episode { view.begin_correction(id, window, cx); } }); } }))
                                                .item(PopupMenuItem::new("Forget source").disabled(first_episode.is_none() || busy).on_click({ let handler = remove_weak.clone(); move |_, _, cx| { let _ = handler.update(cx, |view, cx| { if let Some(source) = first_source { view.forgetting = Some(source); cx.notify(); } }); } }))
                                        }))))
                                .child(div().id(belief_element_id("belief-expansion", dimension, belief_index)).when(expanded, |this| {
                                    if supporting_details.is_empty() && counterexample_details.is_empty() {
                                        this.child(div().pl(px(spacing::LG)).text_size(px(META_SIZE)).text_color(theme.text_muted).child("The referenced choices are outside the loaded evidence page."))
                                    } else {
                                        let this = if supporting_details.is_empty() { this } else { this
                                            .child(div().pl(px(spacing::LG)).text_size(px(META_SIZE)).font_weight(FontWeight::SEMIBOLD).child("Evidence"))
                                            .children(supporting_details.into_iter().map(|(inferred, detail)| div().pl(px(spacing::LG)).text_size(px(META_SIZE)).text_color(theme.text_muted).when(inferred, |this| this.text_color(theme.text_faint)).child(detail)))
                                        };
                                        if counterexample_details.is_empty() { this } else { this
                                            .child(div().pl(px(spacing::LG)).text_size(px(META_SIZE)).font_weight(FontWeight::SEMIBOLD).child("Against"))
                                            .children(counterexample_details.into_iter().map(|(inferred, detail)| div().pl(px(spacing::LG)).text_size(px(META_SIZE)).text_color(theme.text_muted).when(inferred, |this| this.text_color(theme.text_faint)).child(detail)))
                                        }
                                    }
                                }));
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
                    let correcting = self.correcting == Some(id);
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
                        .rounded(px(CONTROL_RADIUS))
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
                                        .disabled(self.busy)
                                        .on_click(move |_, window, cx| {
                                            let _ = correct_weak.update(cx, |view, cx| {
                                                view.begin_correction(id, window, cx);
                                            });
                                        }),
                                )
                                .child(
                                    Button::new(format!("forget-{id}"))
                                        .label("Forget source")
                                        .small()
                                        .ghost()
                                        .disabled(self.busy)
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
                                                .disabled(self.busy)
                                                .on_click({
                                                    let weak = weak.clone();
                                                    move |_, _, cx| {
                                                        let _ = weak.update(cx, |view, cx| {
                                                            view.correcting = None;
                                                            cx.notify();
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new("save-correction")
                                                .label("Save correction")
                                                .small()
                                                .disabled(
                                                    self.busy
                                                        || self
                                                            .correction_input
                                                            .read(cx)
                                                            .value()
                                                            .trim()
                                                            .is_empty(),
                                                )
                                                .on_click(move |_, window, cx| {
                                                    let _ = save_weak.update(cx, |view, cx| {
                                                        view.save_correction(id, window, cx);
                                                    });
                                                }),
                                        ),
                                ),
                        );
                    }
                    content = content.child(evidence_row);
                }
                if let Some(source) = self.forgetting {
                    content = content.child(div().p(px(spacing::SM)).border_1().border_color(theme.border_strong).rounded(px(CONTROL_RADIUS)).bg(theme.raised)
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Forget this source?"))
                        .child(div().py(px(spacing::XS)).text_color(theme.text_muted).child("Hull removes the choices it learned from this source and rebuilds without them. The original file is not touched."))
                        .child(h_flex().justify_end().gap(px(spacing::XS))
                            .child(Button::new("cancel-forget-source").label("Cancel").small().ghost().disabled(self.busy).on_click({ let weak = weak.clone(); move |_, _, cx| { let _ = weak.update(cx, |view, cx| { view.forgetting = None; cx.notify(); }); } }))
                            .child(Button::new("confirm-forget-source").label("Forget").small().disabled(self.busy).on_click({ let weak = weak.clone(); move |_, _, cx| { let _ = weak.update(cx, |view, cx| view.confirm_forget(source, cx)); } }))));
                }
            }
        }
        page = page.child(content);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{ModelDimension, belief_element_id};
    use std::collections::HashSet;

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
}
