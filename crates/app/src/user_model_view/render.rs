use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex, switch::Switch};
use hull_core::UserProfileSnapshot;

use super::{Confirmation, ProfileChange, UserModelView};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};

impl Render for UserModelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));
        if let Some(notice) = &self.notice {
            content = content.child(
                div()
                    .id("profile-notice")
                    .role(gpui::Role::Status)
                    .w_full()
                    .px(px(spacing::SM))
                    .py(px(spacing::XS))
                    .bg(theme.raised)
                    .text_color(theme.text)
                    .text_size(px(BODY_SIZE))
                    .child(notice.clone()),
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
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .child(self.render_learning(profile, cx));
        if !learning || profile.rewrite_required {
            let message = if learning {
                "The profile needs rebuilding before it can be used for decisions."
            } else {
                "Learning is paused. Update now is unavailable until learning resumes."
            };
            content = content.child(
                div()
                    .id("profile-learning-status")
                    .role(gpui::Role::Status)
                    .aria_label(message)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(message),
            );
        }
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::SM))
                .child("Profile")
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .child(if profile.text.is_empty() {
                            "No profile yet.".to_owned()
                        } else {
                            profile.text.clone()
                        }),
                ),
        );
        content = content
            .child(self.render_actions(profile, window, cx))
            .child(self.render_evidence(profile, window, cx));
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
        let revision = profile.revision;
        let learning = profile.learning_enabled;
        let weak = cx.weak_entity();
        h_flex()
            .justify_between()
            .gap(px(spacing::MD))
            .child(div().child("Learn from answers and overrides"))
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

    fn render_actions(
        &self,
        profile: &UserProfileSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rewrite_weak = cx.weak_entity();
        let reset_weak = cx.weak_entity();
        let reset_disabled = self.busy || (profile.text.is_empty() && profile.evidence.is_empty());
        let reset = Button::new("profile-reset")
            .label("Reset profile")
            .small()
            .outline()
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
            reset.into_any_element()
        } else {
            crate::theme::focus_ring(reset, &self.reset_focus, window, cx).into_any_element()
        };
        h_flex()
            .gap(px(spacing::SM))
            .child(
                Button::new("profile-rebuild")
                    .label("Update now")
                    .small()
                    .outline()
                    .disabled(self.busy || !profile.learning_enabled || profile.evidence.is_empty())
                    .on_click(move |_, _, cx| {
                        rewrite_weak
                            .update(cx, |view, cx| view.change(ProfileChange::Rewrite, cx))
                            .ok();
                    }),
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
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child("Evidence");
        if profile.evidence.is_empty() {
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("No evidence yet."),
            );
        }
        for evidence in &profile.evidence {
            let evidence_id = evidence.id;
            let weak = cx.weak_entity();
            let mut row = h_flex()
                .items_start()
                .justify_between()
                .gap(px(spacing::MD))
                .child(div().flex_1().min_w_0().child(evidence.text.clone()));
            if matches!(self.confirmation, Some(Confirmation::Forget(id)) if id == evidence_id) {
                row = row.child(self.render_confirmation(
                    Confirmation::Forget(evidence_id),
                    window,
                    cx,
                ));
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
            content = content.child(row);
        }
        content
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
