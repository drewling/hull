use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::{Disableable, ElementExt as _};
use hull_core::UserProfileSnapshot;

use super::{ProfileChange, UserModelView};
use crate::components::{settings_row, settings_row_shell, settings_section};
use crate::hull_row::HullRow;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing};
use crate::toast_stack::ToastWindowExt as _;

mod evidence_text;
use evidence_text::format_evidence_text;

const FORGET_BUTTON_WIDTH: f32 = 70.0;
/// A comfortable reading width for the profile.
const PROFILE_TEXT_WIDTH: f32 = 560.0;

impl Render for UserModelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));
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
        if self.active
            && self.dismissed
            && !self.loading
            && !window.has_toast1::<Self>(("profile", cx.entity_id()), cx)
            && let Some(error) = self.reload_error.clone()
        {
            let failure = self.failure.clone();
            content = content.child(
                crate::components::action_button(
                    "profile-dismissed-retry",
                    crate::components::ActionVariant::Default,
                    crate::components::ActionSize::Small,
                )
                .label("Retry loading profile")
                .disabled(self.busy || self.confirmation.is_some())
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.dismissed {
                        view.retry_reload(&failure, &error, window, cx);
                    }
                })),
            );
        }
        if let Some(profile) = &self.profile {
            content = content.child(self.render_profile(profile, window, cx));
        }
        div()
            .id("user-profile-view")
            .key_context("Learned")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.confirmation.is_some()
                    || this.busy
                    || !crate::components::is_plain_activation(event)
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
        let mut body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(self.render_learning(profile, cx));
        if profile.text.is_empty() && profile.evidence.is_empty() {
            body = body.child(crate::components::empty_state(
                gpui_kit::assets::IconName::Sparkles,
                "Nothing learned yet",
                "As you answer questions and override choices, Hull will start to build a profile here.",
                cx,
            ));
        } else {
            body = body
                .child(self.render_summary(profile, cx))
                .child(self.render_evidence(profile, window, cx));
        }
        body.child(self.render_reset(profile, window, cx))
    }

    fn render_learning(
        &self,
        profile: &UserProfileSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let revision = profile.revision;
        let learning = profile.learning_enabled;
        let weak = cx.weak_entity();
        settings_row("Learn from answers and corrections", None::<&str>, cx).child(
            crate::components::toggle("profile-learning", learning, self.busy, cx)
                .accessibility_label(if self.reload_error.is_some() {
                    "Learn from answers and corrections (last loaded setting)"
                } else {
                    "Learn from answers and corrections"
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

    /// The profile text, with Update now beside its heading and the reason to use it.
    fn render_summary(
        &self,
        profile: &UserProfileSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let learning = profile.learning_enabled;
        let status = (!learning || profile.rewrite_required).then(|| {
            let message = match (learning, self.reload_error.is_some()) {
                (true, true) => "This profile was out of date when it last loaded.",
                (false, true) => "Learning was off when this profile last loaded.",
                (true, false) => "Hull won’t use this profile until you update it.",
                (false, false) => "Learning is off, so this profile can’t be updated.",
            };
            div()
                .id("profile-learning-status")
                .role(gpui::Role::Status)
                .aria_label(message)
                .child(message)
                .into_any_element()
        });
        let update = crate::components::action_button(
            "profile-rebuild",
            crate::components::ActionVariant::Default,
            crate::components::ActionSize::Small,
        )
        .label("Update now")
        .disabled(self.busy || !profile.learning_enabled || profile.evidence.is_empty())
        .on_click(cx.listener(|this, _, _, cx| this.change(ProfileChange::Rewrite, cx)))
        .into_any_element();
        settings_section("Profile", status, Some(update), cx).child(
            div()
                .w_full()
                .max_w(px(PROFILE_TEXT_WIDTH))
                .pt(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .child(if profile.text.is_empty() {
                    "No profile yet.".to_owned()
                } else {
                    profile.text.clone()
                }),
        )
    }

    /// Reset sits last; it stays disabled until there is something to reset.
    fn render_reset(
        &self,
        profile: &UserProfileSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let reset_weak = cx.weak_entity();
        let reset_disabled = self.busy || (profile.text.is_empty() && profile.evidence.is_empty());
        let reset = crate::components::action_button(
            "profile-reset",
            if reset_disabled {
                crate::components::ActionVariant::Default
            } else {
                crate::components::ActionVariant::Destructive
            },
            crate::components::ActionSize::Small,
        )
        .label("Reset profile")
        .tab_stop(false)
        .disabled(reset_disabled)
        .on_click(move |_, window, cx| {
            reset_weak
                .update(cx, |view, cx| view.begin_confirmation(window, cx))
                .ok();
        });
        let reset = if reset_disabled {
            reset.into_any_element()
        } else {
            crate::components::inset_focus_control(
                reset,
                &self.reset_focus,
                window,
                cx,
                (crate::theme::CONTROL_HEIGHT_SM / 2., true),
            )
            .into_any_element()
        };
        settings_row(
            "Reset profile",
            Some("Remove this profile and all evidence."),
            cx,
        )
        .on_prepaint(crate::components::reveal_focused(
            self.scroll.clone(),
            self.reset_focus.clone(),
            self.reset_was_focused.clone(),
        ))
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
            .map(|evidence| self.render_evidence_row(evidence, window, cx))
            .collect::<Vec<_>>();
        let count = profile.evidence.len();
        let count = div()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(format!(
                "{count} {}",
                if count == 1 { "item" } else { "items" }
            ))
            .into_any_element();
        settings_section("Evidence", None, Some(count), cx)
            .when(rows.is_empty(), |group| {
                group.child(
                    div()
                        .py(px(spacing::SM))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No evidence yet."),
                )
            })
            .children(rows)
    }

    /// One evidence row: the question and answer, all of it once selected, and its Forget action.
    fn render_evidence_row(
        &self,
        evidence: &hull_core::ProfileEvidence,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let evidence_id = evidence.id;
        let weak = cx.weak_entity();
        let text = format_evidence_text(&evidence.text);
        let summary = if self.expanded_evidence.contains(&evidence_id) {
            div().child(text.clone())
        } else {
            let mut lines = text.lines();
            let question = lines.next().unwrap_or_default().to_owned();
            let answer = lines
                .clone()
                .find(|line| line.starts_with("Answer: "))
                .or_else(|| lines.next())
                .map(str::to_owned);
            div().child(div().truncate().child(question)).children(
                answer.map(|answer| div().truncate().text_color(theme.text_muted).child(answer)),
            )
        };
        let summary = HullRow::new(format!("profile-evidence-{evidence_id}"))
            .accessibility_label(text)
            .focusable()
            .px(px(spacing::SM))
            .py(px(spacing::XXS))
            .child(summary.flex_1().min_w_0().text_size(px(BODY_SIZE)))
            .on_click(cx.listener(move |view, _, _, cx| {
                if !view.expanded_evidence.remove(&evidence_id) {
                    view.expanded_evidence.insert(evidence_id);
                }
                cx.notify();
            }));
        let mut row = settings_row_shell()
            .flex_nowrap()
            .items_start()
            .child(div().flex_1().min_w_0().mx(px(-spacing::SM)).child(summary));
        if let (Some(focus), Some((row_focus, was_focused))) = (
            self.evidence_focus.get(&evidence_id),
            self.evidence_reveal.get(&evidence_id),
        ) {
            row = row
                .track_focus(row_focus)
                .on_prepaint(crate::components::reveal_focused(
                    self.scroll.clone(),
                    row_focus.clone(),
                    was_focused.clone(),
                ));
            let button = crate::components::action_button(
                format!("profile-forget-{evidence_id}"),
                crate::components::ActionVariant::Default,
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
