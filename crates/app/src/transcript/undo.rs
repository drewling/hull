use gpui::{Context, Window, div, prelude::*, px};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use super::UndoPhase;
use crate::{
    theme::{BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, Theme, focus_ring},
    transcript::TranscriptView,
};

impl TranscriptView {
    pub(crate) fn undo_menu_item_enabled(&self) -> bool {
        (self.undo_phase == UndoPhase::Ready && self.undo_file_count.is_some_and(|count| count > 0))
            || self.undo_check_error.is_some()
    }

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
            let focus = self.undo_confirm_focus.clone();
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

    pub(super) fn render_undo_feedback(
        &self,
        window: &Window,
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
            return Some(self.render_undo_confirmation(window, theme, cx));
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
            .text_size(px(BODY_SIZE))
            .text_color(theme.text_muted)
            .child("No file changes to undo.")
    }

    fn render_undo_confirmation(
        &self,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let count = self.undo_file_count.unwrap_or_default();
        let undo_focus = self.undo_confirm_focus.clone();
        let cancel_focus = self.undo_cancel_focus.clone();
        div()
            .key_context("TranscriptUndoConfirmation")
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match confirmation_key_action(
                    event.keystroke.key.as_str(),
                    this.undo_confirm_focus.is_focused(window),
                    this.undo_cancel_focus.is_focused(window),
                ) {
                    ConfirmationAction::Close => {
                        this.undo_phase = UndoPhase::Ready;
                        let focus = this.undo_button_focus.clone();
                        cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
                        cx.notify();
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    ConfirmationAction::Focus(next) => {
                        let focus = match next {
                            ConfirmationFocus::Undo => this.undo_confirm_focus.clone(),
                            ConfirmationFocus::Cancel => this.undo_cancel_focus.clone(),
                        };
                        focus.focus(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    ConfirmationAction::Confirm => {
                        this.confirm_undo_file_changes(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    ConfirmationAction::Cancel => {
                        this.undo_phase = UndoPhase::Ready;
                        let focus = this.undo_button_focus.clone();
                        cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
                        cx.notify();
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    ConfirmationAction::Ignore => {}
                }
            }))
            .child(div().flex_1().text_color(theme.text).child(format!(
                "Restore {count} {}?",
                plural(count, "file", "files")
            )))
            .child(focus_ring(
                div().child(
                    Button::new("transcript-undo-confirm")
                        .label("Undo")
                        .small()
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_undo_file_changes(cx))),
                ),
                &undo_focus,
                window,
                theme,
            ))
            .child(focus_ring(
                div().child(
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
                ),
                &cancel_focus,
                window,
                theme,
            ))
    }

    fn render_undo_result(
        result: &Result<hull_runtime::ProjectUndoResult, String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut details = div().flex_1().min_w_0().flex().flex_col().gap_1();
        match result {
            Ok(result) => details = Self::append_undo_success(details, result, theme),
            Err(error) => {
                details = details.child(
                    div()
                        .text_color(theme.status_error)
                        .child(format!("Couldn't undo file changes: {error}")),
                );
                details = details.child(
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
        div()
            .w_full()
            .flex()
            .items_start()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(details)
            .child(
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
                .text_size(px(BODY_SIZE))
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
            "{} changed after this undo was saved, left as is",
            plural_count(count, "file", "files")
        )));
        for conflict in &result.conflicts {
            let path = middle_truncate(&conflict.path.to_string(), 64);
            feedback = feedback.child(
                div()
                    .w_full()
                    .flex()
                    .gap_2()
                    .text_size(px(BODY_SIZE))
                    .child(
                        div()
                            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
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

pub(crate) fn undo_confirmation_tab_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("tab", gpui::NoAction, Some("TranscriptUndoConfirmation")),
        gpui::KeyBinding::new(
            "shift-tab",
            gpui::NoAction,
            Some("TranscriptUndoConfirmation"),
        ),
    ]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfirmationFocus {
    Undo,
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfirmationAction {
    Close,
    Confirm,
    Cancel,
    Focus(ConfirmationFocus),
    Ignore,
}

fn confirmation_key_action(
    key: &str,
    undo_focused: bool,
    cancel_focused: bool,
) -> ConfirmationAction {
    match key {
        "escape" => ConfirmationAction::Close,
        "enter" | "space" if undo_focused => ConfirmationAction::Confirm,
        "enter" | "space" if cancel_focused => ConfirmationAction::Cancel,
        "tab" => ConfirmationAction::Focus(next_confirmation_focus(undo_focused, cancel_focused)),
        _ => ConfirmationAction::Ignore,
    }
}

fn next_confirmation_focus(undo_focused: bool, cancel_focused: bool) -> ConfirmationFocus {
    if cancel_focused {
        ConfirmationFocus::Undo
    } else if undo_focused {
        ConfirmationFocus::Cancel
    } else {
        ConfirmationFocus::Undo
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
    use super::{ConfirmationAction, ConfirmationFocus, confirmation_key_action, middle_truncate};

    #[test]
    fn undo_confirmation_escape_closes_and_tab_stays_on_its_actions() {
        assert_eq!(
            confirmation_key_action("escape", true, false),
            ConfirmationAction::Close
        );
        assert_eq!(
            confirmation_key_action("tab", true, false),
            ConfirmationAction::Focus(ConfirmationFocus::Cancel)
        );
        assert_eq!(
            confirmation_key_action("tab", false, true),
            ConfirmationAction::Focus(ConfirmationFocus::Undo)
        );
        assert_eq!(
            confirmation_key_action("tab", true, false),
            ConfirmationAction::Focus(ConfirmationFocus::Cancel)
        );
        assert_eq!(
            confirmation_key_action("tab", false, true),
            ConfirmationAction::Focus(ConfirmationFocus::Undo)
        );
    }

    #[test]
    fn unrelated_keys_do_not_change_undo_confirmation_focus() {
        assert_eq!(
            confirmation_key_action("a", true, false),
            ConfirmationAction::Ignore
        );
    }

    #[test]
    fn undo_confirmation_enter_and_space_activate_only_the_focused_action() {
        for key in ["enter", "space"] {
            assert_eq!(
                confirmation_key_action(key, true, false),
                ConfirmationAction::Confirm
            );
            assert_eq!(
                confirmation_key_action(key, false, true),
                ConfirmationAction::Cancel
            );
            assert_eq!(
                confirmation_key_action(key, false, false),
                ConfirmationAction::Ignore
            );
        }
    }

    #[gpui::test]
    fn focused_undo_and_cancel_buttons_activate_on_enter_and_space(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{Context, Render, Window, div, prelude::*};
        use gpui_component::{button::Button, button::ButtonVariants};

        struct ActivationHarness {
            undo_focus: gpui::FocusHandle,
            cancel_focus: gpui::FocusHandle,
            undo_activations: usize,
            cancel_activations: usize,
        }

        impl Render for ActivationHarness {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .key_context("TranscriptUndoConfirmation")
                    .capture_key_down(cx.listener(
                        |this, event: &gpui::KeyDownEvent, window, cx| {
                            let action = confirmation_key_action(
                                event.keystroke.key.as_str(),
                                this.undo_focus.is_focused(window),
                                this.cancel_focus.is_focused(window),
                            );
                            match action {
                                ConfirmationAction::Confirm => this.undo_activations += 1,
                                ConfirmationAction::Cancel => this.cancel_activations += 1,
                                ConfirmationAction::Close
                                | ConfirmationAction::Focus(_)
                                | ConfirmationAction::Ignore => return,
                            }
                            window.prevent_default();
                            cx.stop_propagation();
                            cx.notify();
                        },
                    ))
                    .child(crate::theme::focus_ring(
                        div().child(Button::new("undo-keyboard-test").label("Undo").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.undo_activations += 1;
                                cx.notify();
                            }),
                        )),
                        &self.undo_focus,
                        window,
                        &crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false),
                    ))
                    .child(crate::theme::focus_ring(
                        div().child(
                            Button::new("cancel-keyboard-test")
                                .label("Cancel")
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_activations += 1;
                                    cx.notify();
                                })),
                        ),
                        &self.cancel_focus,
                        window,
                        &crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false),
                    ))
            }
        }

        test_cx.update(gpui_kit::init);
        for (key, focus_undo) in [
            ("enter", true),
            ("space", true),
            ("enter", false),
            ("space", false),
        ] {
            let (view, window) = test_cx.add_window_view(|_, cx| {
                let undo_focus = cx.focus_handle().tab_stop(true);
                let cancel_focus = cx.focus_handle().tab_stop(true);
                ActivationHarness {
                    undo_focus,
                    cancel_focus,
                    undo_activations: 0,
                    cancel_activations: 0,
                }
            });
            window.update(|window, cx| {
                let view = view.read(cx);
                let focus = if focus_undo {
                    view.undo_focus.clone()
                } else {
                    view.cancel_focus.clone()
                };
                focus.focus(window, cx);
            });
            window.simulate_keystrokes(key);
            window.run_until_parked();
            let counts = window.update(|_, cx| {
                let view = view.read(cx);
                (view.undo_activations, view.cancel_activations)
            });
            assert_eq!(counts, if focus_undo { (1, 0) } else { (0, 1) });
        }
    }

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
