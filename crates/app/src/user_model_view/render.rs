use gpui::{Context, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::{Disableable, ElementExt as _};
use hull_core::UserProfileSnapshot;

use super::{ProfileChange, TellHull, UserModelView};
use crate::components::{
    settings_group, settings_row, settings_row_box, settings_row_shell, settings_row_text,
    settings_section,
};
use crate::hull_row::HullRow;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, spacing};
use crate::toast_stack::ToastWindowExt as _;

mod evidence_text;
use evidence_text::evidence_parts;

impl Render for UserModelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));
        // A refresh of what is already on screen stays quiet, so the page doesn't flash.
        if self.busy || (self.loading && self.profile.is_none()) {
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
            && self.failure.dismissed()
            && !self.loading
            && !window.has_toast1::<Self>(("profile", cx.entity_id()), cx)
            && let Some(error) = self.reload_error.clone()
        {
            let failure = self.failure.clone();
            content = content.child(
                crate::components::action_button(
                    "profile-dismissed-retry",
                    crate::components::ActionVariant::Default,
                    crate::components::ActionSize::Default,
                )
                .label("Retry loading profile")
                .disabled(self.busy || self.confirmation.is_some())
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.failure.dismissed() {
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
        let mut body =
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::LG))
                .child(settings_section(
                    "Learning",
                    None,
                    settings_group(cx).child(self.render_learning(profile, cx)),
                    cx,
                ));
        if profile.text.is_empty() && profile.evidence.is_empty() {
            body = body.child(crate::components::empty_state(
                gpui_kit::assets::IconName::Sparkles,
                "Nothing learned yet",
                "As you answer questions and override choices, Hull will start to build a profile here.",
                cx,
            ));
        } else {
            body = body
                .child(self.render_summary(profile, window, cx))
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
        settings_row(
            "Learn from answers and corrections",
            Some("Turn off to stop new updates."),
            cx,
        )
        .child(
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

    /// The profile as short points; Hull keeps it up to date itself.
    fn render_summary(
        &self,
        profile: &UserProfileSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let text = if profile.text.is_empty() {
            "No profile yet."
        } else {
            &profile.text
        };
        let points = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .enumerate()
            .map(|(index, line)| match line.strip_prefix("- ") {
                Some(point) => self.render_point(index, point, window, cx),
                None => div().p(px(spacing::XXS)).child(line.to_owned()),
            })
            .collect::<Vec<_>>();
        settings_section(
            "Profile",
            (!profile.text.is_empty())
                .then_some("To fix a point, tell Hull, or forget what it’s based on."),
            settings_group(cx).child(
                div()
                    .w_full()
                    .p(px(spacing::XXS))
                    .flex()
                    .flex_col()
                    .text_size(px(BODY_SIZE))
                    .children(points),
            ),
            cx,
        )
    }

    /// One profile point; Tell Hull shows while the row is hovered or has the keyboard.
    fn render_point(
        &self,
        index: usize,
        point: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let group = gpui::SharedString::from(format!("profile-point-{index}"));
        let (focus, was_focused) = window
            .use_keyed_state(gpui::ElementId::from(group.clone()), cx, |_, cx| {
                (
                    cx.focus_handle(),
                    std::rc::Rc::<std::cell::Cell<bool>>::default(),
                )
            })
            .read(cx)
            .clone();
        let shown = focus.contains_focused(window, cx) && window.last_input_was_keyboard();
        let said = point.to_owned();
        let button = crate::components::action_button(
            format!("profile-tell-hull-{index}"),
            crate::components::ActionVariant::Default,
            crate::components::ActionSize::Default,
        )
        .label("Tell Hull")
        .accessibility_label(format!("Tell Hull this is wrong: {point}"))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(TellHull(said.clone()))));
        let row = settings_row_box(HullRow::new(group.clone()).group(group.clone()))
            .min_h(px(crate::theme::CONTROL_HEIGHT + 2. * spacing::XXS))
            .py(px(spacing::XXS))
            .gap(px(spacing::XS))
            .child("•")
            .child(div().flex_1().min_w_0().child(point.to_owned()))
            .child(
                div()
                    .flex_shrink_0()
                    // Transparent rather than hidden, so it keeps its place and its focus.
                    .when(!shown, |button| {
                        button
                            .opacity(0.)
                            .group_hover(group, |button| button.opacity(1.))
                    })
                    .child(button),
            );
        div()
            .w_full()
            .track_focus(&focus)
            .on_prepaint(crate::components::reveal_focused(
                self.scroll.clone(),
                focus.clone(),
                was_focused,
            ))
            .child(row)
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
            crate::components::ActionVariant::Default,
            crate::components::ActionSize::Default,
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
                (crate::theme::CONTROL_HEIGHT / 2., true),
            )
            .into_any_element()
        };
        div()
            .flex()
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
        let empty = rows.is_empty().then(|| {
            settings_row_shell()
                .text_color(theme.text_muted)
                .child("No evidence yet.")
        });
        settings_section(
            "What this is based on",
            None,
            settings_group(cx).children(empty).children(rows),
            cx,
        )
    }

    /// One evidence row: what the user said, then the question and day. Selecting it shows all of
    /// it; Forget shows while the row is hovered or has the keyboard.
    fn render_evidence_row(
        &self,
        evidence: &hull_core::ProfileEvidence,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let evidence_id = evidence.id;
        let weak = cx.weak_entity();
        let (said, question) = evidence_parts(&evidence.text);
        let meta = if question.is_empty() {
            crate::format::short_date(evidence.at)
        } else {
            format!("{question} · {}", crate::format::short_date(evidence.at))
        };
        let expanded = self.expanded_evidence.contains(&evidence_id);
        let label = format!("{said}\n{meta}");
        let [said, meta] =
            [said, meta].map(|line| div().when(!expanded, |line| line.truncate()).child(line));
        let group = gpui::SharedString::from(format!("profile-evidence-{evidence_id}"));
        let row = HullRow::new(group.clone())
            .accessibility_label(label)
            .focusable()
            .group(group.clone());
        let mut row = settings_row_box(row)
            .child(settings_row_text(said, Some(meta), cx))
            .on_click(cx.listener(move |view, _, _, cx| {
                if !view.expanded_evidence.remove(&evidence_id) {
                    view.expanded_evidence.insert(evidence_id);
                }
                cx.notify();
            }));
        let mut outer = div().w_full();
        if let (Some(focus), Some((row_focus, was_focused))) = (
            self.evidence_focus.get(&evidence_id),
            self.evidence_reveal.get(&evidence_id),
        ) {
            outer = outer
                .track_focus(row_focus)
                .on_prepaint(crate::components::reveal_focused(
                    self.scroll.clone(),
                    row_focus.clone(),
                    was_focused.clone(),
                ));
            let shown = row_focus.contains_focused(window, cx) && window.last_input_was_keyboard();
            let button = crate::components::action_button(
                format!("profile-forget-{evidence_id}"),
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Default,
            )
            .label("Forget")
            .tab_stop(false)
            .disabled(self.busy)
            .on_click(move |_, window, cx| {
                weak.update(cx, |view, cx| view.forget(evidence_id, window, cx))
                    .ok();
                cx.stop_propagation();
            });
            row = row.child(
                div()
                    .flex_shrink_0()
                    .when(!shown, |button| {
                        // Transparent rather than hidden, so it keeps its place and its focus.
                        button
                            .opacity(0.)
                            .group_hover(group, |button| button.opacity(1.))
                    })
                    .child(crate::components::inset_focus_control(
                        button,
                        focus,
                        window,
                        cx,
                        (crate::theme::CONTROL_HEIGHT / 2., true),
                    )),
            );
        }
        outer.child(row)
    }
}
