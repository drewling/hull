use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex, switch::Switch};
use hull_core::UserProfileSnapshot;

use super::{Confirmation, ProfileChange, UserModelView};
use crate::components::page_title;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, META_SIZE, spacing};

impl Render for UserModelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut content = div().w_full().max_w(px(CHAT_COLUMN_MAX_WIDTH)).mx_auto()
            .p(px(spacing::XL)).flex().flex_col().gap(px(spacing::LG))
            .child(page_title("User model"))
            .child(div().text_size(px(BODY_SIZE)).text_color(theme.text_muted)
                .child("A global profile of how you make decisions, learned from your answers and overrides."));
        if let Some(notice) = &self.notice {
            content = content.child(div().text_size(px(BODY_SIZE)).child(notice.clone()));
        }
        if self.loading || self.busy {
            content = content.child(div().child(if self.busy {
                "Updating profile…"
            } else {
                "Loading profile…"
            }));
        }
        if let Some(profile) = &self.profile {
            content = content.child(self.render_profile(profile, cx));
        }
        div()
            .id("user-profile-view")
            .track_focus(&self.focus)
            .w_full()
            .h_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(content)
    }
}

impl UserModelView {
    fn render_profile(
        &self,
        profile: &UserProfileSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.hull_theme();
        let revision = profile.revision;
        let learning = profile.learning_enabled;
        let weak = cx.weak_entity();
        let mut content = div().flex().flex_col().gap(px(spacing::MD)).child(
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
                ),
        );
        if profile.rewrite_required {
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if learning {
                        "The profile needs rebuilding before it can be used for decisions."
                    } else {
                        "Learning is paused. The profile will rebuild when learning resumes."
                    }),
            );
        }
        content = content.child(
            div()
                .text_size(px(BODY_SIZE))
                .child(if profile.text.is_empty() {
                    "No profile yet.".to_owned()
                } else {
                    profile.text.clone()
                }),
        );
        content = content
            .child(self.render_actions(profile, cx))
            .child(self.render_evidence(profile, cx));
        if let Some(confirmation) = self.confirmation {
            content = content.child(self.render_confirmation(confirmation, revision, cx));
        }
        content
    }

    fn render_actions(
        &self,
        profile: &UserProfileSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rewrite_weak = cx.weak_entity();
        let reset_weak = cx.weak_entity();
        h_flex()
            .gap(px(spacing::SM))
            .child(
                Button::new("profile-rebuild")
                    .label("Update now")
                    .small()
                    .ghost()
                    .disabled(self.busy || !profile.learning_enabled || profile.evidence.is_empty())
                    .on_click(move |_, _, cx| {
                        rewrite_weak
                            .update(cx, |view, cx| view.change(ProfileChange::Rewrite, cx))
                            .ok();
                    }),
            )
            .child(
                Button::new("profile-reset")
                    .label("Reset profile")
                    .small()
                    .ghost()
                    .disabled(self.busy)
                    .on_click(move |_, _, cx| {
                        reset_weak
                            .update(cx, |view, cx| {
                                view.confirmation = Some(Confirmation::Reset);
                                cx.notify();
                            })
                            .ok();
                    }),
            )
    }

    fn render_evidence(
        &self,
        profile: &UserProfileSnapshot,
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
            content = content.child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(spacing::MD))
                    .child(div().flex_1().min_w_0().child(evidence.text.clone()))
                    .child(
                        Button::new(format!("profile-forget-{evidence_id}"))
                            .label("Forget")
                            .small()
                            .ghost()
                            .disabled(self.busy)
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |view, cx| {
                                    view.confirmation = Some(Confirmation::Forget(evidence_id));
                                    cx.notify();
                                })
                                .ok();
                            }),
                    ),
            );
        }
        content
    }

    fn render_confirmation(
        &self,
        confirmation: Confirmation,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let confirm_weak = cx.weak_entity();
        let cancel_weak = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(match confirmation {
                Confirmation::Forget(_) => "Forget this evidence and rebuild the profile?",
                Confirmation::Reset => "Reset the profile and forget all evidence?",
            })
            .child(
                h_flex()
                    .gap(px(spacing::SM))
                    .child(
                        Button::new("profile-confirm")
                            .label("Confirm")
                            .small()
                            .on_click(move |_, _, cx| {
                                confirm_weak
                                    .update(cx, |view, cx| {
                                        view.change(
                                            match confirmation {
                                                Confirmation::Forget(evidence) => {
                                                    ProfileChange::Forget { revision, evidence }
                                                }
                                                Confirmation::Reset => {
                                                    ProfileChange::Reset { revision }
                                                }
                                            },
                                            cx,
                                        )
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new("profile-cancel")
                            .label("Cancel")
                            .small()
                            .ghost()
                            .on_click(move |_, _, cx| {
                                cancel_weak
                                    .update(cx, |view, cx| {
                                        view.confirmation = None;
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    ),
            )
    }
}
