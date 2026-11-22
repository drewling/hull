use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Icon, Sizable, h_flex, switch::Switch};
use hull_core::UserProfileSnapshot;

use super::{Confirmation, ProfileChange, UserModelView};
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, COMPOSER_INPUT_SIZE, META_SIZE, SURFACE_RADIUS,
    learned_layout, spacing,
};

/// Section headings in the approved Learned frames: 16px semibold, with 13px muted explanations.
const SECTION_HEADING_SIZE: f32 = 16.0;
/// The empty state's icon disc, from the frame (44px with a 14px glyph).
const EMPTY_ICON_DISC: f32 = 44.0;
const EMPTY_ICON_SIZE: f32 = 14.0;
/// The empty-state explanation wraps to centred lines of about this width.
const EMPTY_TEXT_MAX_WIDTH: f32 = 300.0;
/// The Learned empty icon uses the rose seat tone (FigCraft color/seat-symbol-rose), as drawn.
const EMPTY_ICON_TONE: usize = 4;

fn heading(text: &'static str) -> gpui::Div {
    div()
        .text_size(px(SECTION_HEADING_SIZE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text)
}

impl Render for UserModelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        if let Some(id) = self.restore_forget_focus.take() {
            cx.on_next_frame(window, move |this, window, cx| {
                if let Some(focus) = this.evidence_focus.get(&id) {
                    focus.focus(window, cx);
                }
            });
        }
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
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key.eq_ignore_ascii_case("tab")
                    && this.move_evidence_focus(event.keystroke.modifiers.shift, window, cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if !this.busy
                    && !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && event.keystroke.key.eq_ignore_ascii_case("escape")
                    && this.confirmation.is_some()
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
                if this.confirm_focus.is_focused(window) && this.confirmation.is_some() {
                    this.confirm(cx);
                } else if this.cancel_focus.is_focused(window) && this.confirmation.is_some() {
                    this.cancel_confirmation(window, cx);
                } else if this.reset_focus.is_focused(window)
                    && this.profile.as_ref().is_some_and(|profile| {
                        !profile.text.is_empty() || !profile.evidence.is_empty()
                    })
                {
                    this.begin_confirmation(Confirmation::Reset, window, cx);
                } else if let Some(id) = this
                    .evidence_focus
                    .iter()
                    .find_map(|(id, focus)| focus.is_focused(window).then_some(*id))
                {
                    this.begin_confirmation(Confirmation::Forget(id), window, cx);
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
            .mt(px(-learned_layout::BODY_TOP_SHIFT))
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
        if matches!(self.confirmation, Some(Confirmation::Reset)) {
            content = content.child(self.render_confirmation(Confirmation::Reset, window, cx));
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
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Pause learning to stop new updates to this profile."),
                    ),
            )
            .child(
                Switch::new("profile-learning")
                    .checked(learning)
                    .disabled(self.busy)
                    .accessibility_label("Learn from answers and overrides")
                    .on_change(move |_, _, cx| {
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
                    .text_size(px(COMPOSER_INPUT_SIZE))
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
            .w(px(learned_layout::RESET_BUTTON_WIDTH))
            .h(px(learned_layout::RESET_BUTTON_HEIGHT))
            .relative()
            .top(px(-learned_layout::RESET_BUTTON_Y_SHIFT))
            .tab_stop(false)
            .disabled(reset_disabled)
            .on_click(move |_, window, cx| {
                reset_weak
                    .update(cx, |view, cx| {
                        view.begin_confirmation(Confirmation::Reset, window, cx)
                    })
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
            .top(px(-learned_layout::FOOTER_ROW_SHIFT))
            .justify_between()
            .items_center()
            .gap(px(spacing::MD))
            .pt(px(spacing::MD))
            .border_t_1()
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

    /// One evidence row: its text and either a Forget button or, while confirming, the confirmation.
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
            .px(px(spacing::LG))
            .py(px(spacing::SM))
            .when(position > 0, |row| {
                row.border_t_1().border_color(theme.border)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(BODY_SIZE))
                    .child(evidence.text.clone()),
            );
        if matches!(self.confirmation, Some(Confirmation::Forget(id)) if id == evidence_id) {
            row =
                row.child(self.render_confirmation(Confirmation::Forget(evidence_id), window, cx));
        } else if let Some(focus) = self.evidence_focus.get(&evidence_id) {
            let button = Button::new(format!("profile-forget-{evidence_id}"))
                .label("Forget")
                .small()
                .outline()
                .tab_stop(false)
                .disabled(self.busy)
                .on_click(move |_, window, cx| {
                    weak.update(cx, |view, cx| {
                        view.begin_confirmation(Confirmation::Forget(evidence_id), window, cx)
                    })
                    .ok();
                });
            row = row.child(crate::theme::focus_ring(button, focus, window, cx));
        }
        row
    }

    fn render_confirmation(
        &self,
        confirmation: Confirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let confirm_weak = cx.weak_entity();
        let cancel_weak = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when(matches!(confirmation, Confirmation::Reset), |view| {
                view.child("Reset the profile and forget all evidence?")
            })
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

/// The approved empty state: nothing learned yet, with no profile or evidence sections to show.
fn render_empty_state_body(cx: &mut Context<UserModelView>) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(spacing::XS))
        .pt(px(spacing::XXXL + spacing::XS))
        .pb(px(spacing::XXXL))
        .child(
            div()
                .size(px(EMPTY_ICON_DISC))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.surface)
                .child(
                    Icon::new(gpui_kit::assets::IconName::Sparkles)
                        .size(px(EMPTY_ICON_SIZE))
                        .text_color(theme.seat_tones[EMPTY_ICON_TONE]),
                ),
        )
        .child(heading("Nothing learned yet"))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .text_color(theme.text_muted)
                .text_center()
                .max_w(px(EMPTY_TEXT_MAX_WIDTH))
                .child("As you answer questions and override choices, Hull will start to build a profile here."),
        )
}
