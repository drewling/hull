use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex};
use hull_core::UserProfileSnapshot;

use super::{ProfileChange, UserModelView};
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, LARGE_BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing,
};

mod empty;
mod evidence_text;
use empty::render_empty_state_body;
use evidence_text::format_evidence_text;

const LEARNING_HELPER_TOP_SHIFT: f32 = 1.0;
const LEARNING_SWITCH_TOP_SHIFT: f32 = -5.0;
const LEARNING_SWITCH_LEFT_SHIFT: f32 = 1.0;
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
        if let Some(notice) = &self.notice {
            content = content.child(
                div()
                    .id("profile-notice")
                    .role(gpui::Role::Status)
                    .w_full()
                    .py(px(spacing::XS))
                    .bg(theme.raised)
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .child(notice.clone()),
            );
        }
        if let Some(error) = self.reload_error.clone().filter(|_| !self.loading) {
            content = content.child(
                div()
                    .id("profile-reload-error")
                    .role(gpui::Role::Status)
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .child(error)
                    .child(
                        Button::new("profile-load-retry")
                            .label("Retry")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload_error = None;
                                this.reload(None, cx);
                            })),
                    ),
            );
        }
        if self.loading || self.busy {
            content = content.child(div().child(if self.busy {
                "Updating profile…"
            } else {
                "Loading profile…"
            }));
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
                if !this.busy
                    && !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && event.keystroke.key.eq_ignore_ascii_case("escape")
                    && this.confirmation
                {
                    this.cancel_confirmation(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if this.busy
                    || event.is_held
                    || event.keystroke.modifiers.modified()
                    || !matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    return;
                }
                if this.confirm_focus.is_focused(window) && this.confirmation {
                    this.confirm(cx);
                } else if this.cancel_focus.is_focused(window) && this.confirmation {
                    this.cancel_confirmation(window, cx);
                } else if this.reset_focus.is_focused(window)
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
            let message = if learning {
                "The profile needs rebuilding before it can be used for decisions."
            } else {
                "Learning is paused. Update now is unavailable until learning resumes."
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
        let mut content = div()
            .w_full()
            .flex_1()
            .flex()
            .flex_col()
            .child(body)
            .child(self.render_reset(profile, window, cx));
        if self.confirmation {
            content = content.child(self.render_confirmation(window, cx));
        }
        content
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
                    .relative()
                    .top(px(LEARNING_SWITCH_TOP_SHIFT))
                    .left(px(LEARNING_SWITCH_LEFT_SHIFT))
                    .accessibility_label("Learn from answers and overrides")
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
        Button::new("profile-rebuild")
            .label("Update now")
            .small()
            .outline()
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
        let reset = Button::new("profile-reset")
            .label("Reset profile")
            .small()
            .w(px(RESET_BUTTON_WIDTH))
            .h(px(crate::theme::CONTROL_HEIGHT_SM))
            .relative()
            .top(px(-RESET_BUTTON_Y_SHIFT))
            .tab_stop(false)
            .disabled(reset_disabled)
            .on_click(move |_, window, cx| {
                reset_weak
                    .update(cx, |view, cx| view.begin_confirmation(window, cx))
                    .ok();
            });
        let reset = if reset_disabled {
            reset.outline().into_any_element()
        } else {
            crate::theme::focus_ring(reset.danger(), &self.reset_focus, window, cx)
                .into_any_element()
        };
        h_flex()
            .w_full()
            .relative()
            .top(px(-spacing::XS))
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
                div()
                    .w_full()
                    .mt(px(spacing::XS))
                    .flex()
                    .flex_col()
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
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
        if let Some(focus) = self.evidence_focus.get(&evidence_id) {
            let button = Button::new(format!("profile-forget-{evidence_id}"))
                .label("Forget")
                .small()
                .w(px(FORGET_BUTTON_WIDTH))
                .h(px(crate::theme::CONTROL_HEIGHT_SM))
                .outline()
                .tab_stop(false)
                .disabled(self.busy)
                .on_click(move |_, window, cx| {
                    weak.update(cx, |view, cx| view.forget(evidence_id, window, cx))
                        .ok();
                });
            row = row.child(crate::theme::focus_ring(button, focus, window, cx));
        }
        row
    }

    fn render_confirmation(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let confirm_weak = cx.weak_entity();
        let cancel_weak = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child("Reset the profile and forget all evidence?")
            .child(
                h_flex()
                    .gap(px(spacing::SM))
                    .child(crate::theme::focus_ring(
                        Button::new("profile-confirm")
                            .label("Confirm")
                            .danger()
                            .small()
                            .tab_stop(false)
                            .on_click(move |_, _, cx| {
                                confirm_weak.update(cx, |view, cx| view.confirm(cx)).ok();
                            }),
                        &self.confirm_focus,
                        window,
                        cx,
                    ))
                    .child(crate::theme::focus_ring(
                        Button::new("profile-cancel")
                            .label("Cancel")
                            .small()
                            .ghost()
                            .tab_stop(false)
                            .on_click(move |_, window, cx| {
                                cancel_weak
                                    .update(cx, |view, cx| view.cancel_confirmation(window, cx))
                                    .ok();
                            }),
                        &self.cancel_focus,
                        window,
                        cx,
                    )),
            )
    }
}
