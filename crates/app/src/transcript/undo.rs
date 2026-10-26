use gpui::{Context, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, IconName, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
};

use super::UndoPhase;
use crate::{
    theme::{CONTROL_RADIUS, META_SIZE, Theme, focus_ring},
    transcript::TranscriptView,
};

impl TranscriptView {
    pub(crate) fn request_undo_file_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.undo_phase == UndoPhase::Disabled {
            self.undo_result = Some(Err("Available when the seat is idle".to_owned()));
        } else if self.undo_phase == UndoPhase::Checking {
            self.undo_result = Some(Err(
                "Checking for file changes. Try again shortly.".to_owned()
            ));
        } else if self.undo_check_error.is_some() {
            self.refresh_undo_availability(cx);
        } else if self.undo_file_count.is_some_and(|count| count > 0) {
            self.undo_phase = UndoPhase::Confirming;
            self.undo_result = None;
            let focus = self.undo_confirmation_focus.clone();
            cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
        } else {
            self.undo_result = Some(Err("No file changes to undo".to_owned()));
        }
        cx.notify();
    }

    pub(super) fn refresh_undo_availability(&mut self, cx: &mut Context<Self>) {
        self.undo_generation = self.undo_generation.wrapping_add(1);
        self.undo_task = None;
        if self.undo_phase == UndoPhase::Disabled {
            self.undo_file_count = None;
            self.undo_check_error = None;
            return;
        }
        let generation = self.undo_generation;
        let target = self.target;
        let data = self.data.clone();
        self.undo_file_count = None;
        self.undo_check_error = None;
        self.undo_phase = UndoPhase::Checking;
        self.undo_task = Some(cx.spawn(async move |this, cx| {
            let result = data.latest_project_undo_file_count(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.undo_generation != generation {
                    return;
                }
                match result {
                    Ok(Some(count)) => this.undo_file_count = (count > 0).then_some(count),
                    Ok(None) => this.undo_file_count = None,
                    Err(error) => this.undo_check_error = Some(error),
                }
                this.undo_phase = UndoPhase::Ready;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn confirm_undo_file_changes(&mut self, cx: &mut Context<Self>) {
        if self.undo_phase != UndoPhase::Confirming || self.undo_file_count.unwrap_or_default() == 0
        {
            return;
        }
        self.undo_phase = UndoPhase::Restoring;
        self.undo_result = None;
        let target = self.target;
        let generation = self.undo_generation;
        let data = self.data.clone();
        self.undo_task = Some(cx.spawn(async move |this, cx| {
            let result = data.undo_latest_project_turn(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.undo_generation != generation {
                    return;
                }
                this.undo_phase = UndoPhase::Ready;
                match result {
                    Ok(result) => {
                        if result.conflicts.is_empty() {
                            this.undo_file_count = None;
                        } else {
                            this.undo_file_count = Some(result.conflicts.len());
                        }
                        this.undo_result = Some(Ok(result));
                    }
                    Err(error) => this.undo_result = Some(Err(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn dismiss_undo_result(&mut self, cx: &mut Context<Self>) {
        self.undo_result = None;
        cx.notify();
    }

    pub(super) fn render_undo_button(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let undo_available = self.undo_phase == UndoPhase::Ready
            && self.undo_file_count.is_some_and(|count| count > 0);
        let undo_label = if self.undo_phase == UndoPhase::Checking {
            "Checking…"
        } else if self.undo_phase == UndoPhase::Restoring {
            "Restoring…"
        } else {
            "Undo file changes"
        };
        let undo_reason = if self.undo_phase == UndoPhase::Disabled {
            "Available when the seat is idle"
        } else if self.undo_phase == UndoPhase::Checking {
            "Checking for file changes"
        } else if self.undo_file_count.is_none() {
            "No file changes to undo"
        } else {
            "Restore files from this seat's last change. Shell commands aren't undone."
        };
        let mut undo_button = Button::new("transcript-undo-file-changes")
            .icon(IconName::Undo2)
            .label(undo_label)
            .small()
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(theme.text_muted.into())
                    .hover(theme.hover.into())
                    .active(theme.selected.into()),
            )
            .tooltip(undo_reason)
            .h(px(28.))
            .rounded(px(CONTROL_RADIUS))
            .text_size(px(META_SIZE))
            .text_color(if undo_available || self.undo_check_error.is_some() {
                theme.text_muted
            } else {
                theme.disabled_text
            })
            .disabled(!undo_available);
        if self.undo_check_error.is_some() && self.undo_phase == UndoPhase::Ready {
            undo_button = Button::new("transcript-undo-file-changes")
                .icon(IconName::Undo2)
                .label("Undo file changes")
                .small()
                .custom(
                    ButtonCustomVariant::new(cx)
                        .foreground(theme.text_muted.into())
                        .hover(theme.hover.into())
                        .active(theme.selected.into()),
                )
                .tooltip("Couldn't check for file changes. Retry.")
                .h(px(28.))
                .rounded(px(CONTROL_RADIUS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.request_undo_file_changes(window, cx);
                }));
        } else {
            undo_button = undo_button.on_click(cx.listener(|this, _, window, cx| {
                this.request_undo_file_changes(window, cx);
            }));
        }
        focus_ring(
            div()
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.request_undo_file_changes(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(undo_button.tab_stop(false)),
            &self.undo_button_focus,
            window,
            theme,
        )
    }

    pub(super) fn render_undo_feedback(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if let Some(error) = &self.undo_check_error {
            return Some(Self::render_undo_check_error(error, theme, cx));
        }
        if self.undo_phase == UndoPhase::Ready
            && self.undo_file_count.is_none()
            && self.undo_result.is_none()
        {
            return Some(Self::render_undo_empty(theme));
        }
        if self.undo_phase == UndoPhase::Confirming {
            return Some(self.render_undo_confirmation(theme, cx));
        }

        let result = self.undo_result.as_ref()?;
        Some(Self::render_undo_result(result, theme, cx))
    }

    fn render_undo_check_error(error: &str, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(
                div()
                    .flex_1()
                    .text_color(theme.status_error)
                    .child(format!("Couldn't check for file changes: {error}")),
            )
            .child(
                Button::new("transcript-undo-check-retry")
                    .label("Retry")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_undo_availability(cx);
                    })),
            )
    }

    fn render_undo_empty(theme: &Theme) -> gpui::Div {
        div()
            .w_full()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(12.))
            .text_color(theme.text_muted)
            .child("No file changes to undo.")
    }

    fn render_undo_confirmation(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let count = self.undo_file_count.unwrap_or_default();
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .track_focus(&self.undo_confirmation_focus)
            .tab_stop(true)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" | "space" => this.confirm_undo_file_changes(cx),
                    "escape" => {
                        this.undo_phase = UndoPhase::Ready;
                        let focus = this.undo_button_focus.clone();
                        cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(div().flex_1().text_color(theme.text).child(format!(
                "Restore {count} {}?",
                plural(count, "file", "files")
            )))
            .child(
                Button::new("transcript-undo-confirm")
                    .label("Undo")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_undo_file_changes(cx))),
            )
            .child(
                Button::new("transcript-undo-cancel")
                    .label("Cancel")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.undo_phase = UndoPhase::Ready;
                        let focus = this.undo_button_focus.clone();
                        cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
                        cx.notify();
                    })),
            )
    }

    fn render_undo_result(
        result: &Result<hull_runtime::ProjectUndoResult, String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut feedback = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface);
        match result {
            Ok(result) => feedback = Self::append_undo_success(feedback, result, theme),
            Err(error) => {
                feedback = feedback.child(
                    div()
                        .text_color(theme.status_error)
                        .child(format!("Couldn't undo file changes: {error}")),
                );
                feedback = feedback.child(
                    div().flex().items_center().gap_2().child(
                        Button::new("transcript-undo-retry")
                            .label("Retry")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.undo_result = None;
                                this.request_undo_file_changes(window, cx);
                            })),
                    ),
                );
            }
        }
        feedback.child(
            Button::new("transcript-undo-dismiss")
                .label("Dismiss")
                .small()
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.dismiss_undo_result(cx))),
        )
    }

    fn append_undo_success(
        mut feedback: gpui::Div,
        result: &hull_runtime::ProjectUndoResult,
        theme: &Theme,
    ) -> gpui::Div {
        if !result.restored_paths.is_empty() {
            let count = result.restored_paths.len();
            feedback = feedback.child(div().text_color(theme.text).child(format!(
                "Restored {} {}",
                count,
                plural(count, "file", "files")
            )));
        }
        if !result.already_restored_paths.is_empty() && result.restored_paths.is_empty() {
            feedback = feedback.child(
                div()
                    .text_color(theme.text)
                    .child("These files were already restored."),
            );
        }
        if !result.conflicts.is_empty() {
            feedback = Self::append_undo_conflicts(feedback, result, theme);
        }
        feedback.child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child("Shell commands aren't undone."),
        )
    }

    fn append_undo_conflicts(
        mut feedback: gpui::Div,
        result: &hull_runtime::ProjectUndoResult,
        theme: &Theme,
    ) -> gpui::Div {
        let count = result.conflicts.len();
        feedback = feedback.child(div().text_color(theme.status_waiting).child(format!(
            "{} changed since, left as is",
            plural_count(count, "file", "files")
        )));
        for conflict in &result.conflicts {
            let path = middle_truncate(&conflict.path.to_string(), 64);
            feedback = feedback.child(
                div()
                    .w_full()
                    .flex()
                    .gap_2()
                    .text_size(px(12.))
                    .child(
                        div()
                            .max_w(px(420.))
                            .truncate()
                            .font_family("monospace")
                            .text_color(theme.text)
                            .child(path),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(conflict.reason.clone()),
                    ),
            );
        }
        feedback
    }
}

fn plural(count: usize, singular: &'static str, plural_word: &'static str) -> &'static str {
    if count == 1 { singular } else { plural_word }
}

fn plural_count(count: usize, singular: &'static str, plural_word: &'static str) -> String {
    format!("{count} {}", plural(count, singular, plural_word))
}

fn middle_truncate(value: &str, max_chars: usize) -> String {
    let chars: Vec<_> = value.chars().collect();
    if chars.len() <= max_chars {
        return value.to_owned();
    }
    let retained = max_chars.saturating_sub(1);
    let leading = retained.div_ceil(2);
    let trailing = retained / 2;
    format!(
        "{}…{}",
        chars[..leading].iter().collect::<String>(),
        chars[chars.len() - trailing..].iter().collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::middle_truncate;

    #[test]
    fn undo_conflict_paths_middle_truncate_without_splitting_unicode() {
        assert_eq!(middle_truncate("src/main.rs", 20), "src/main.rs");
        assert_eq!(middle_truncate("abcdefghij", 7), "abc…hij");
        assert_eq!(
            middle_truncate("src/猫猫猫/very-long-file.rs", 12),
            "src/猫猫…le.rs"
        );
    }
}
