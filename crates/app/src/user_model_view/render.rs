//! The page frame: header, control bar, notices, the forget confirmation and
//! the loading, failed and empty states around the belief and evidence lists.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, FontWeight, IntoElement, Render,
    StatefulInteractiveElement, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::switch::Switch;
use gpui_component::{Disableable, InteractiveElementExt as _, Selectable, Sizable, h_flex};
use hull_core::ModelScope;

use super::UserModelView;
use super::interaction::{
    UserModelActivity, choice_count_label, choice_word, forget_scope_copy, model_controls_enabled,
    model_controls_status, schedule_list_focus_restore,
};
use crate::components::{error_state, loading_state};
use crate::theme::{
    BODY_SIZE, CONTROL_RADIUS, META_SIZE, PAGE_TITLE_LINE, PAGE_TITLE_SIZE, PROJECT_HOME_MAX_WIDTH,
    SURFACE_RADIUS, Theme, spacing,
};

pub(super) fn setting_row(
    label: String,
    description: impl IntoElement,
    control: impl IntoElement,
    theme: &Theme,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(px(spacing::MD))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .child(div().text_size(px(BODY_SIZE)).child(label))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(description),
                ),
        )
        .child(control)
}

impl Render for UserModelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(focus) = self.pending_list_focus_restore.take() {
            schedule_list_focus_restore(focus, window, cx);
        }
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let notice = self.notice.as_ref().map(|_| {
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(self.render_notice(&theme))
                .into_any_element()
        });
        let content = div()
            .w_full()
            .max_w(px(PROJECT_HOME_MAX_WIDTH))
            .mx_auto()
            .p(px(spacing::XL))
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(Self::render_header(&theme))
            .child(self.render_control_bar(&theme, window, cx))
            .children(notice)
            .children(self.render_forget_confirmation(&theme, cx))
            .children(self.render_body(&theme, window, cx));
        div()
            .id("learned-scroll-viewport")
            .debug_selector(|| "learned-scroll-viewport".to_owned())
            .track_scroll(&self.scroll_handle)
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
            .overflow_y_scroll()
            .lock_scroll_axis()
            .vertical_scrollbar(&self.scroll_handle)
            .bg(theme.bg)
            .text_color(theme.text)
            .child(content.flex_none().h_auto().min_h_full())
    }
}

impl UserModelView {
    fn render_header(theme: &Theme) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(PAGE_TITLE_SIZE))
                    .line_height(px(PAGE_TITLE_LINE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Learned"),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("How you decide, from decisions you import and corrections you make."),
            )
    }

    /// Choice count plus the last update time, or why choices are missing.
    fn choice_summary(&self) -> String {
        let bundle = self.bundle.as_ref();
        let summary = if self.failed && bundle.is_none() {
            "Choices unavailable".to_owned()
        } else if let Some(bundle) = bundle {
            let count = bundle.evidence.episodes.len();
            if bundle.evidence.next.is_some() {
                format!("{count}+ {}", choice_word(count))
            } else {
                choice_count_label(count)
            }
        } else {
            "Loading choices".to_owned()
        };
        let updated = bundle
            .and_then(|bundle| bundle.snapshot.active_revision.as_ref())
            .map(|revision| crate::format::local_month_day_time(revision.committed_at()));
        match updated {
            Some(updated) => format!("{summary} · Updated {updated}"),
            None => summary,
        }
    }

    fn render_control_bar(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.border)
            .rounded(px(SURFACE_RADIUS))
            .overflow_hidden()
            .child(self.render_scope_toggle(theme, window, cx))
            .when(self.loading && self.bundle.is_some(), |this| {
                this.child(
                    div()
                        .w_full()
                        .px(px(spacing::MD))
                        .py(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Loading…"),
                )
            })
            .children(self.render_switches(theme, window, cx))
            .child(self.render_update(theme, window, cx))
            .when(self.shows_import_panel(), |this| {
                this.child(self.render_import_panel(theme, window, cx))
            })
    }

    fn render_reload_error(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        error_state(
            "user-model-reload-retry",
            "Couldn't load what Hull has learned.",
            self.loading,
            cx.listener(|view, _, _, cx| view.reload(cx)),
            theme,
        )
        .into_any_element()
    }

    fn render_scope_toggle(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let project_scope = matches!(self.scope, ModelScope::Project(_));
        let scope_disabled = self.activity.is_busy();
        let project_weak = cx.entity().downgrade();
        let everywhere_weak = project_weak.clone();
        setting_row(
            "Scope".to_owned(),
            "Choose where these decisions apply.",
            h_flex()
                .items_center()
                .gap(px(spacing::XXXS))
                .p(px(spacing::XXXS))
                .border_1()
                .border_color(if self.scope_focus.is_focused(window) {
                    theme.focus
                } else {
                    theme.border
                })
                .rounded(px(CONTROL_RADIUS))
                .bg(theme.surface)
                .track_focus(&self.scope_focus)
                .tab_stop(true)
                .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                    let should_switch = match event.keystroke.key.as_str() {
                        "left" => matches!(view.scope, ModelScope::OwnerGlobal),
                        "right" => matches!(view.scope, ModelScope::Project(_)),
                        _ => false,
                    };
                    if should_switch && !view.activity.is_busy() {
                        view.toggle_scope(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Button::new("user-model-scope-project")
                        .label("This project")
                        .small()
                        .selected(project_scope)
                        .disabled(scope_disabled)
                        .tab_stop(false)
                        .on_click(move |_, _, cx| {
                            let _ = project_weak.update(cx, |view, cx| {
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
                        .disabled(scope_disabled)
                        .tab_stop(false)
                        .on_click(move |_, _, cx| {
                            let _ = everywhere_weak.update(cx, |view, cx| {
                                if matches!(view.scope, ModelScope::Project(_)) {
                                    view.toggle_scope(cx);
                                }
                            });
                        }),
                ),
            theme,
        )
    }

    fn render_switches(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let snapshot = self.bundle.as_ref().map(|bundle| &bundle.snapshot);
        let status = model_controls_status(snapshot.is_some(), self.loading);
        let disabled =
            !model_controls_enabled(snapshot.is_some(), self.loading, self.failed, self.activity);
        let switch = |id: &'static str,
                      label: &'static str,
                      description: &'static str,
                      learning: bool,
                      focus: &gpui::FocusHandle,
                      cx: &mut Context<Self>| {
            let weak = cx.entity().downgrade();
            let description = description.to_owned();
            let control = div()
                .track_focus(focus)
                .tab_stop(true)
                .when(focus.is_focused(window), |this| {
                    this.rounded(px(CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme.focus)
                })
                .when_some(snapshot, |this, snapshot| {
                    this.child(
                        Switch::new(id)
                            .checked(if learning {
                                snapshot.controls.learn_enabled()
                            } else {
                                snapshot.controls.use_enabled()
                            })
                            .disabled(disabled)
                            .tab_stop(false)
                            .accessibility_label(label)
                            .on_change(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.toggle_control(learning, cx);
                                });
                            }),
                    )
                })
                .when(snapshot.is_none(), |this| {
                    let state = status.unwrap_or("Status unavailable");
                    this.child(
                        div()
                            .id(format!("{id}-status"))
                            .role(gpui::Role::Status)
                            .aria_label(format!("{label}: {state}"))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(state),
                    )
                });
            setting_row(label.to_owned(), description, control, theme).into_any_element()
        };
        vec![
            switch(
                "user-model-learn",
                "Learn",
                "Add choices and corrections to what Hull has learned.",
                true,
                &self.learn_focus,
                cx,
            ),
            switch(
                "user-model-suggest",
                "Suggest answers",
                "Use this model to suggest Inbox answers.",
                false,
                &self.suggest_focus,
                cx,
            ),
        ]
    }

    fn render_update(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let update_reason = self.update_reason();
        let update_disabled = self.activity.is_busy() || update_reason.is_some();
        let weak = cx.entity().downgrade();
        let summary = self.choice_summary();
        let new_choices = self.new_choice_count();
        let detail = div()
            .flex()
            .flex_col()
            .gap(px(spacing::XXXS))
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(summary)
            .when(new_choices > 0, |this| {
                let has_more = self
                    .bundle
                    .as_ref()
                    .is_some_and(|bundle| bundle.evidence.next.is_some());
                let count = if has_more {
                    format!("{new_choices}+")
                } else {
                    new_choices.to_string()
                };
                this.child(format!(
                    "{count} new {} since the last update.",
                    choice_word(new_choices)
                ))
            });
        let update_button = Button::new("user-model-update")
            .label(if self.activity == UserModelActivity::Updating {
                "Updating…"
            } else {
                "Update now"
            })
            .small()
            .ghost()
            .tab_stop(false)
            .disabled(update_disabled)
            .loading(self.activity == UserModelActivity::Updating)
            .tooltip(update_reason.unwrap_or("Rebuild the project model from active sources."))
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.update_user_model(cx);
                });
            });
        let update_button = div()
            .border_1()
            .border_color(if update_disabled {
                theme.border_strong
            } else {
                theme.border
            })
            .rounded(px(CONTROL_RADIUS))
            .child(update_button);
        let update_control = h_flex()
            .min_w_0()
            .max_w(px(320.0))
            .items_center()
            .justify_end()
            .gap(px(spacing::SM))
            .when_some(update_reason, |this, reason| {
                this.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .max_w(px(240.0))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .text_right()
                        .child(reason),
                )
            })
            .child(update_button);
        setting_row(
            "Model".to_owned(),
            detail,
            div()
                .track_focus(&self.update_focus)
                .tab_stop(true)
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(if self.update_focus.is_focused(window) {
                    theme.focus
                } else {
                    gpui::transparent_black().into()
                })
                .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                    view.handle_update_key(event, window, cx);
                }))
                .child(update_control),
            theme,
        )
    }

    /// Saved or failed notice, shown only while it has content. The saved
    /// notice fades out when it is replaced by the next interaction.
    fn render_notice(&self, theme: &Theme) -> AnyElement {
        let line = div()
            .id("user-model-notice")
            .role(gpui::Role::Status)
            .w_full()
            .min_h(px(META_SIZE + spacing::XS))
            .text_size(px(META_SIZE))
            .text_color(if self.notice_is_error {
                theme.status_error
            } else {
                theme.text_muted
            });
        let Some(notice) = &self.notice else {
            return line.into_any_element();
        };
        let line = line.child(notice.clone());
        if self.notice_fading_revision == Some(self.notice_revision) {
            line.with_animation(
                format!("user-model-saved-notice-{}", self.notice_revision),
                Animation::new(Duration::from_millis(240)),
                |element, delta| element.opacity(1.0 - delta),
            )
            .into_any_element()
        } else {
            line.into_any_element()
        }
    }

    fn new_choice_count(&self) -> usize {
        let Some(bundle) = self.bundle.as_ref() else {
            return 0;
        };
        bundle
            .snapshot
            .active_revision
            .as_ref()
            .map_or(0, |revision| {
                bundle
                    .evidence
                    .episodes
                    .iter()
                    .filter(|episode| {
                        episode.recorded_at().as_utc() > revision.committed_at().as_utc()
                    })
                    .count()
            })
    }

    fn render_forget_confirmation(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let source = self.forgetting?;
        let cancel_weak = cx.entity().downgrade();
        let confirm_weak = cancel_weak.clone();
        Some(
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
                        .child(forget_scope_copy(self.bundle.as_ref(), source)),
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
                )
                .into_any_element(),
        )
    }

    /// Loading, failed with Retry, never learned, or the lists themselves.
    fn render_body(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(bundle) = self.bundle.as_ref() else {
            if self.failed {
                return vec![self.render_reload_error(theme, cx)];
            }
            if self.loading {
                return vec![
                    loading_state("Loading what Hull has learned…", theme).into_any_element(),
                ];
            }
            return Vec::new();
        };
        let Some(revision) = bundle.snapshot.active_revision.as_ref() else {
            let mut body = Vec::with_capacity(2);
            if self.failed {
                body.push(self.render_reload_error(theme, cx));
                body.push(render_stale_bundle_notice(theme));
            }
            body.push(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::SM))
                    .child(div().text_size(px(BODY_SIZE)).child("Nothing learned yet"))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Import past decisions to give Hull something to learn from."),
                    )
                    .when(self.shows_empty_import_action(), |this| {
                        this.child(self.render_import_action(
                            "user-model-empty-import",
                            "Import decisions…".to_owned(),
                            theme,
                            window,
                            cx,
                        ))
                    })
                    .into_any_element(),
            );
            return body;
        };
        let mut body = Vec::with_capacity(3 + bundle.evidence.episodes.len());
        if self.failed {
            body.push(self.render_reload_error(theme, cx));
            body.push(render_stale_bundle_notice(theme));
        }
        body.push(self.render_belief_list(bundle, revision, theme, window, cx));
        body.extend(self.render_evidence_list(bundle, theme, cx));
        body
    }
}

fn render_stale_bundle_notice(theme: &Theme) -> AnyElement {
    div()
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child("Showing last loaded data.")
        .into_any_element()
}
