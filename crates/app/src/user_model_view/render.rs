use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::{Disableable, ElementExt as _, h_flex};
use hull_core::UserProfileSnapshot;

use super::{ProfileChange, UserModelView};
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, LARGE_BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing,
};
use std::rc::Rc;

mod empty;
mod evidence_text;
use empty::render_empty_state_body;
use evidence_text::format_evidence_text;

const LEARNING_HELPER_TOP_SHIFT: f32 = 1.0;
const BODY_TOP_SHIFT: f32 = 19.0;
const EVIDENCE_ROW_HEIGHT: f32 = 60.0;
const EVIDENCE_TEXT_INSET: f32 = 20.0;
const FORGET_BUTTON_WIDTH: f32 = 70.0;
const RESET_BUTTON_WIDTH: f32 = 100.0;
const RESET_BUTTON_Y_SHIFT: f32 = 6.0;

/// Section headings in the approved Learned frames: 16px semibold, with 13px muted explanations.
const SECTION_HEADING_SIZE: f32 = 16.0;

fn heading(text: &'static str) -> gpui::Div {
    div()
        .text_size(px(SECTION_HEADING_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text)
}

impl Render for UserModelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut content = div()
            .w_full()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(spacing::SM));
        if !self.loading {
            let error = match (&self.notice, &self.reload_error) {
                (Some(notice), Some(reload)) => Some(format!("{notice} {reload}")),
                (Some(notice), None) => Some(notice.clone()),
                (None, Some(reload)) => Some(reload.to_string()),
                (None, None) => None,
            };
            let reload_error = self.reload_error.clone();
            let retry_change = self
                .retry_change
                .as_ref()
                .filter(|change| self.matches_profile_revision(change))
                .cloned();
            if let Some(error) = error.filter(|_| reload_error.is_some() || retry_change.is_some())
            {
                content = content.child(crate::components::error_state(
                    "profile-retry",
                    error,
                    self.busy,
                    cx.listener(move |this, _, window, cx| {
                        if this.loading || this.busy || this.confirmation.is_some() {
                            return;
                        }
                        if let Some(rendered) = &reload_error {
                            if this
                                .reload_error
                                .as_ref()
                                .is_some_and(|live| Rc::ptr_eq(live, rendered))
                            {
                                this.reload(None, cx);
                            }
                        } else if let Some(rendered) = &retry_change
                            && this.reload_error.is_none()
                            && this
                                .retry_change
                                .as_ref()
                                .is_some_and(|live| Rc::ptr_eq(live, rendered))
                            && this.matches_profile_revision(rendered)
                        {
                            this.retry_change = None;
                            match **rendered {
                                ProfileChange::Reset { .. } => this.begin_confirmation(window, cx),
                                change => this.change(change, cx),
                            }
                        }
                    }),
                    cx,
                ));
            } else if let Some(error) = &self.notice {
                content = content.child(crate::components::error_message(
                    "profile-error".into(),
                    error.clone().into(),
                    cx,
                ));
            }
        }
        if self.busy || self.loading {
            let label = if self.busy {
                "Updating profile…"
            } else {
                "Loading profile…"
            };
            content = content.child(crate::components::loading_status(
                "learned-profile-status",
                label,
                cx,
            ));
        }
        if let Some(profile) = &self.profile {
            content = content.child(self.render_profile(profile, window, cx));
        }
        div()
            .id("user-profile-view")
            .key_context("Learned")
            .on_action(cx.listener(
                |this, _: &crate::settings_view::FocusNextSettingsControl, window, cx| {
                    if this.move_evidence_focus(false, window, cx) {
                        window.prevent_default();
                    } else {
                        cx.propagate();
                    }
                },
            ))
            .on_action(cx.listener(
                |this, _: &crate::settings_view::FocusPreviousSettingsControl, window, cx| {
                    if this.move_evidence_focus(true, window, cx) {
                        window.prevent_default();
                    } else {
                        cx.propagate();
                    }
                },
            ))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.confirmation.is_some()
                    || this.busy
                    || event.is_held
                    || event.keystroke.modifiers.modified()
                    || !matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    return;
                }
                if this.reset_focus.is_focused(window)
                    && this.profile.as_ref().is_some_and(|profile| {
                        !profile.text.is_empty() || !profile.evidence.is_empty()
                    })
                {
                    this.begin_confirmation(window, cx);
                } else if let Some(id) = this
                    .evidence_focus
                    .iter()
                    .find_map(|(id, focus)| focus.is_focused(window).then_some(*id))
                {
                    this.forget(id, window, cx);
                } else {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .w_full()
            .flex_1()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(content)
    }
}

impl UserModelView {
    fn matches_profile_revision(&self, change: &ProfileChange) -> bool {
        self.profile.as_ref().is_some_and(|profile| match change {
            ProfileChange::Learning { revision, .. }
            | ProfileChange::Forget { revision, .. }
            | ProfileChange::Reset { revision } => profile.revision == *revision,
            ProfileChange::Rewrite => false,
        })
    }

    fn render_profile(
        &self,
        profile: &UserProfileSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let learning = profile.learning_enabled;
        let mut body = div()
            .w_full()
            .mt(px(-BODY_TOP_SHIFT))
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(self.render_learning(profile, cx));
        if !learning || profile.rewrite_required {
            let message = match (learning, self.reload_error.is_some()) {
                (true, true) => "This profile needed rebuilding when it last loaded.",
                (false, true) => "Learning was paused when this profile last loaded.",
                (true, false) => {
                    "The profile needs rebuilding before it can be used for decisions."
                }
                (false, false) => {
                    "Learning is paused. Update now is unavailable until learning resumes."
                }
            };
            body = body.child(
                div()
                    .id("profile-learning-status")
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(message),
            );
        }
        if profile.text.is_empty() && profile.evidence.is_empty() {
            body = body.child(self.render_empty_state(cx));
        } else {
            body = body
                .child(self.render_summary(profile, window, cx))
                .child(self.render_evidence(profile, window, cx));
        }
        div()
            .w_full()
            .flex_1()
            .flex()
            .flex_col()
            .child(body)
            .child(self.render_reset(profile, window, cx))
    }

    fn render_learning(
        &self,
        profile: &UserProfileSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let revision = profile.revision;
        let learning = profile.learning_enabled;
        let weak = cx.weak_entity();
        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap(px(spacing::MD))
            .pt(px(spacing::SM))
            .pb(px(spacing::LG))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXXS))
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Learn from answers and overrides"),
                    )
                    .child(
                        div()
                            .relative()
                            .top(px(LEARNING_HELPER_TOP_SHIFT))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Pause learning to stop new updates to this profile."),
                    ),
            )
            .child(
                crate::components::toggle("profile-learning", learning, self.busy, cx)
                    .self_start()
                    .accessibility_label(if self.reload_error.is_some() {
                        "Learn from answers and overrides (last loaded setting)"
                    } else {
                        "Learn from answers and overrides"
                    })
                    .on_change(move |_, _, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.change(
                                ProfileChange::Learning {
                                    revision,
                                    enabled: !learning,
                                },
                                cx,
                            )
                        })
                        .ok();
                    }),
            )
    }

    /// Update now: present on every profile state, disabled while nothing can be rebuilt.
    fn update_now_button(&self, profile: &UserProfileSnapshot, cx: &mut Context<Self>) -> Button {
        let rewrite_weak = cx.weak_entity();
        crate::components::action_button(
            "profile-rebuild",
            crate::components::ActionVariant::Outline,
            crate::components::ActionSize::Small,
        )
        .label("Update now")
        .disabled(self.busy || !profile.learning_enabled || profile.evidence.is_empty())
        .on_click(move |_, _, cx| {
            rewrite_weak
                .update(cx, |view, cx| view.change(ProfileChange::Rewrite, cx))
                .ok();
        })
    }

    /// The approved empty state. There is nothing to rebuild yet, so it offers no Update now.
    fn render_empty_state(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(spacing::SM))
            .child(render_empty_state_body(cx))
    }

    /// The profile text on a quiet surface, with Update now beside its heading.
    fn render_summary(
        &self,
        profile: &UserProfileSnapshot,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(heading("Profile"))
                    .child(self.update_now_button(profile, cx)),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("The summary Hull uses to inform its decisions."),
            )
            .child(
                div()
                    .w_full()
                    .mt(px(spacing::XS))
                    .p(px(spacing::LG))
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.surface)
                    .text_size(px(LARGE_BODY_SIZE))
                    .child(if profile.text.is_empty() {
                        "No profile yet.".to_owned()
                    } else {
                        profile.text.clone()
                    }),
            )
    }

    /// Reset sits last, behind a divider; it stays disabled until there is something to reset.
    fn render_reset(
        &self,
        profile: &UserProfileSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let reset_weak = cx.weak_entity();
        let reset_disabled = self.busy || (profile.text.is_empty() && profile.evidence.is_empty());
        let reset = crate::components::action_button(
            "profile-reset",
            if reset_disabled {
                crate::components::ActionVariant::Outline
            } else {
                crate::components::ActionVariant::Destructive
            },
            crate::components::ActionSize::Small,
        )
        .label("Reset profile")
        .w(px(RESET_BUTTON_WIDTH))
        .tab_stop(false)
        .disabled(reset_disabled)
        .on_click(move |_, window, cx| {
            reset_weak
                .update(cx, |view, cx| view.begin_confirmation(window, cx))
                .ok();
        });
        let reset = if reset_disabled {
            reset
                .relative()
                .top(px(-RESET_BUTTON_Y_SHIFT))
                .into_any_element()
        } else {
            crate::components::inset_focus_control(
                reset,
                &self.reset_focus,
                window,
                cx,
                (crate::theme::CONTROL_HEIGHT_SM / 2., true),
            )
            .top(px(-RESET_BUTTON_Y_SHIFT))
            .into_any_element()
        };
        h_flex()
            .w_full()
            .relative()
            .top(px(-spacing::XS))
            .on_prepaint(crate::components::reveal_focused(
                self.scroll.clone(),
                self.reset_focus.clone(),
                self.reset_was_focused.clone(),
            ))
            .justify_between()
            .items_center()
            .gap(px(spacing::MD))
            .pt(px(spacing::MD))
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .relative()
                    .top(px(spacing::XXXS))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXXS))
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Reset profile"),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Remove this profile and all evidence."),
                    ),
            )
            .child(reset)
    }

    fn render_evidence(
        &self,
        profile: &UserProfileSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let rows = profile
            .evidence
            .iter()
            .enumerate()
            .map(|(position, evidence)| self.render_evidence_row(evidence, position, window, cx))
            .collect::<Vec<_>>();
        let count = profile.evidence.len();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                h_flex()
                    .items_baseline()
                    .gap(px(spacing::XS))
                    .child(heading("Evidence"))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{count} {}",
                                if count == 1 { "item" } else { "items" }
                            )),
                    ),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Answers and overrides that inform this profile."),
            )
            .child(
                crate::components::outlined_surface(div(), theme)
                    .w_full()
                    .mt(px(spacing::XS))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(rows.is_empty(), |group| {
                        group.child(
                            div()
                                .px(px(spacing::LG))
                                .py(px(spacing::SM))
                                .text_size(px(BODY_SIZE))
                                .text_color(theme.text_muted)
                                .child("No evidence yet."),
                        )
                    })
                    .children(rows),
            )
    }

    /// One evidence row and its direct Forget action.
    fn render_evidence_row(
        &self,
        evidence: &hull_core::ProfileEvidence,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let evidence_id = evidence.id;
        let weak = cx.weak_entity();
        let mut row = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(spacing::MD))
            .min_h(px(EVIDENCE_ROW_HEIGHT))
            .pl(px(EVIDENCE_TEXT_INSET))
            .pr(px(spacing::MD))
            .py(px(spacing::SM))
            .when(position > 0, |row| {
                row.border_t_1().border_color(theme.border)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(BODY_SIZE))
                    .child(format_evidence_text(&evidence.text)),
            );
        if let (Some(focus), Some(was_focused)) = (
            self.evidence_focus.get(&evidence_id),
            self.evidence_was_focused.get(&evidence_id),
        ) {
            row = row.on_prepaint(crate::components::reveal_focused(
                self.scroll.clone(),
                focus.clone(),
                was_focused.clone(),
            ));
            let button = crate::components::action_button(
                format!("profile-forget-{evidence_id}"),
                crate::components::ActionVariant::Outline,
                crate::components::ActionSize::Small,
            )
            .label("Forget")
            .w(px(FORGET_BUTTON_WIDTH))
            .tab_stop(false)
            .disabled(self.busy)
            .on_click(move |_, window, cx| {
                weak.update(cx, |view, cx| view.forget(evidence_id, window, cx))
                    .ok();
            });
            row = row.child(crate::components::inset_focus_control(
                button,
                focus,
                window,
                cx,
                (crate::theme::CONTROL_HEIGHT_SM / 2., true),
            ));
        }
        row
    }
}
