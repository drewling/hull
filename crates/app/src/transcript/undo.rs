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
        #[cfg(test)]
        self.undo_dispatch_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
                #[cfg(test)]
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    this.undo_activation_capture_count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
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
                        .on_click(cx.listener(|this, _, _, cx| {
                            #[cfg(test)]
                            this.undo_button_click_count
                                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            this.confirm_undo_file_changes(cx);
                        })),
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
                            #[cfg(test)]
                            this.undo_button_click_count
                                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "Exercises the rendered Undo confirmation through GPUI key dispatch."
    )]
    fn rendered_transcript_undo_confirmation_activates_focused_actions_once(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{TranscriptView, UndoPhase};
        use crate::{seat_view::SeatViewTarget, shell::runtime_data::RuntimeProjectData};
        use gpui::{KeyDownEvent, KeyUpEvent, Keystroke};
        use hull_core::{CommandId, ProjectId, SeatId};
        use hull_runtime::{Runtime, RuntimeCommand, Store};
        use std::sync::atomic::Ordering;

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);

        let directory = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat_id = SeatId::new();
        let store = Store::open(directory.path().join("undo-keyboard.sqlite")).unwrap();
        let runtime =
            Runtime::new(store, directory.path().join("artifacts"), vec![], vec![]).unwrap();
        let runtime_executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime_executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Undo keyboard test".into(),
                root: Some(directory.path().to_owned()),
            }))
            .unwrap();
        runtime_executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: seat_id,
                name: "Builder".into(),
                role: "implementer".into(),
            }))
            .unwrap();
        let seat = runtime_executor
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .into_iter()
            .next()
            .unwrap();
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        let data = RuntimeProjectData::for_test(
            runtime,
            runtime_executor.handle().clone(),
            project,
            "Undo keyboard test",
        );
        for (key, confirm) in [
            ("enter", true),
            ("space", true),
            ("enter", false),
            ("space", false),
        ] {
            let data = data.clone();
            let seat = seat.clone();
            let (view, window) = test_cx.add_window_view(move |window, cx| {
                let undo_button_focus = cx.focus_handle().tab_stop(true);
                TranscriptView::new(data, target, seat, undo_button_focus, window, cx)
            });
            window.update(|_, cx| {
                view.update(cx, |view, _cx| {
                    // Isolate this keyboard dispatch from the asynchronous availability check.
                    view.undo_generation = view.undo_generation.wrapping_add(1);
                    view.undo_task = None;
                    view.undo_phase = UndoPhase::Confirming;
                    view.undo_file_count = Some(1);
                });
            });
            window.update(|window, cx| window.draw(cx).clear(cx));
            let wrapper_focused = (0..32).any(|_| {
                window.update(|window, cx| {
                    let focused = view.read(cx);
                    let wrapper_focused = if confirm {
                        focused.undo_confirm_focus.is_focused(window)
                    } else {
                        focused.undo_cancel_focus.is_focused(window)
                    };
                    if !wrapper_focused {
                        window.focus_next(cx);
                        window.draw(cx).clear(cx);
                    }
                    wrapper_focused
                })
            });
            assert!(
                wrapper_focused,
                "Tab traversal reaches the selected action wrapper"
            );
            let (undo_focused, cancel_focused) = window.update(|window, cx| {
                let view = view.read(cx);
                (
                    view.undo_confirm_focus.is_focused(window),
                    view.undo_cancel_focus.is_focused(window),
                )
            });
            assert_eq!(
                undo_focused, confirm,
                "focus matches the selected Undo action"
            );
            assert_eq!(
                cancel_focused, !confirm,
                "focus matches the selected Cancel action"
            );
            let target_wrapper = window.update(|_, cx| {
                let view = view.read(cx);
                if confirm {
                    view.undo_confirm_focus.clone()
                } else {
                    view.undo_cancel_focus.clone()
                }
            });
            let button_focused = (0..32).any(|_| {
                window.update(|window, cx| {
                    let nested_button_focused = window.focused(cx).is_some_and(|focused| {
                        !target_wrapper.is_focused(window)
                            && target_wrapper.contains(&focused, window)
                    });
                    if !nested_button_focused {
                        window.focus_next(cx);
                        window.draw(cx).clear(cx);
                    }
                    nested_button_focused
                })
            });
            assert!(
                button_focused,
                "Tab traversal reaches the rendered Button inside its focus wrapper"
            );
            let keystroke = Keystroke::parse(key).unwrap();
            window.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            window.simulate_event(KeyUpEvent { keystroke });
            window.update(|window, cx| window.draw(cx).clear(cx));
            window.run_until_parked();

            let (phase, dispatches, captures, button_clicks) = window.update(|_, cx| {
                let view = view.read(cx);
                (
                    view.undo_phase,
                    view.undo_dispatch_count.load(Ordering::SeqCst),
                    view.undo_activation_capture_count.load(Ordering::SeqCst),
                    view.undo_button_click_count.load(Ordering::SeqCst),
                )
            });
            assert_eq!(
                captures, 1,
                "the activation key reaches the transcript capture handler"
            );
            assert_eq!(
                button_clicks, 1,
                "the focused rendered Button activates once"
            );
            if confirm {
                assert_eq!(dispatches, 1, "the focused Undo action dispatches once");
            } else {
                assert_eq!(phase, UndoPhase::Ready);
                assert_eq!(dispatches, 0, "Cancel does not dispatch an undo");
            }
            window.run_until_parked();
            let final_state = window.update(|_, cx| {
                let view = view.read(cx);
                (
                    view.undo_phase,
                    view.undo_dispatch_count.load(Ordering::SeqCst),
                    view.undo_button_click_count.load(Ordering::SeqCst),
                )
            });
            if confirm {
                assert_eq!(
                    final_state.1, 1,
                    "completion does not dispatch the focused Undo action twice"
                );
            } else {
                assert_eq!(final_state, (UndoPhase::Ready, 0, 1));
            }
        }
    }

    #[gpui::test]
    #[allow(
        clippy::too_many_lines,
        reason = "Exercises the mounted confirmation through GPUI dispatch and verifies Runtime file effects."
    )]
    async fn mounted_undo_confirmation_restores_clean_files_and_preserves_conflicts(
        test_cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{TranscriptView, UndoPhase};
        use crate::{seat_view::SeatViewTarget, shell::runtime_data::RuntimeProjectData};
        use hull_core::{
            AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash, ProjectId,
            ProjectRelativePath, RunContext, RunId, RunState, Scope, SeatId, SourceRevision,
            TaskId, Timestamp,
        };
        use hull_runtime::{Runtime, RuntimeCommand, Store};
        use std::sync::atomic::Ordering;

        test_cx.executor().allow_parking();
        test_cx.update(gpui_kit::init);

        let directory = tempfile::tempdir().unwrap();
        let project_root = directory.path().join("project");
        std::fs::create_dir_all(&project_root).unwrap();
        let clean_path = ProjectRelativePath::new("clean.txt").unwrap();
        let conflict_path = ProjectRelativePath::new("conflict.txt").unwrap();
        let project = ProjectId::new();
        let seat_id = SeatId::new();
        let task_id = TaskId::new();
        let run_id = RunId::new();
        let attempt_id = AttemptId::new();
        let store = Store::open(directory.path().join("undo-runtime.sqlite")).unwrap();
        let runtime = Runtime::new(
            store.clone(),
            directory.path().join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let runtime_executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime_executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Undo GPUI test".into(),
                root: Some(project_root.clone()),
            }))
            .unwrap();
        runtime_executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: seat_id,
                name: "Builder".into(),
                role: "implementer".into(),
            }))
            .unwrap();
        runtime_executor
            .block_on(runtime.submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task: task_id,
                title: "Change project files".into(),
                queue_item: hull_core::QueueItemId::new(),
                owner: seat_id,
            }))
            .unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let fence = store
            .acquire_owner(
                seat_id,
                "undo-gpui-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation.as_ref(),
            )
            .unwrap()
            .fence;
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"undo GPUI fixture"),
        );
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run_id,
                    task_id,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision.clone()],
                ),
                &operation.as_ref(),
            )
            .unwrap();
        operation.bind_generation(run_id, attempt_id).unwrap();
        store
            .start_attempt(
                CommandId::new(),
                run_id,
                attempt_id,
                AttemptRouteSnapshot {
                    provider: "capture-only".into(),
                    route: "undo-gpui-test".into(),
                    model: "test-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                fence,
                &operation.as_ref(),
            )
            .unwrap();

        for (path, before, after) in [
            (
                &clean_path,
                b"before clean".as_slice(),
                b"after clean".as_slice(),
            ),
            (
                &conflict_path,
                b"before conflict".as_slice(),
                b"after conflict".as_slice(),
            ),
        ] {
            std::fs::write(project_root.join(path.as_str()), before).unwrap();
            store
                .capture_project_mutation_before(
                    &project_root,
                    project,
                    run_id,
                    seat_id,
                    1,
                    path,
                    fence,
                )
                .unwrap();
            std::fs::write(project_root.join(path.as_str()), after).unwrap();
            store
                .complete_project_mutation_snapshot(
                    project,
                    run_id,
                    seat_id,
                    1,
                    path,
                    &ContentHash::sha256(after),
                    fence,
                )
                .unwrap();
        }
        std::fs::write(
            project_root.join(conflict_path.as_str()),
            b"later human edit",
        )
        .unwrap();
        store
            .transition_attempt(
                CommandId::new(),
                run_id,
                attempt_id,
                AttemptState::Completed,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
        store
            .transition_run(
                CommandId::new(),
                run_id,
                RunState::Completed,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
        operation.complete_generation(&store).unwrap();

        let seat = runtime_executor
            .block_on(runtime.seat_view_snapshot(project, 10))
            .unwrap()
            .seats
            .into_iter()
            .find(|seat| seat.seat == seat_id)
            .unwrap();
        let data = RuntimeProjectData::for_test(
            runtime,
            runtime_executor.handle().clone(),
            project,
            "Undo GPUI test",
        );
        let target = SeatViewTarget {
            project,
            seat: seat_id,
            epoch: 1,
        };
        let (view, window) = test_cx.add_window_view(move |window, cx| {
            let undo_button_focus = cx.focus_handle().tab_stop(true);
            TranscriptView::new(data, target, seat, undo_button_focus, window, cx)
        });
        window.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.undo_generation = view.undo_generation.wrapping_add(1);
                view.undo_task = None;
                view.undo_phase = UndoPhase::Confirming;
                view.undo_file_count = Some(2);
                view.undo_confirm_focus.focus(window, cx);
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.simulate_keystrokes("enter");
        window
            .condition(&view, |view, _cx| view.undo_phase == UndoPhase::Ready)
            .await;

        let (phase, dispatches, undo_result) = window.update(|_, cx| {
            let view = view.read(cx);
            (
                view.undo_phase,
                view.undo_dispatch_count.load(Ordering::SeqCst),
                view.undo_result.clone(),
            )
        });
        assert_eq!(phase, UndoPhase::Ready);
        assert_eq!(dispatches, 1);
        let Some(Ok(result)) = undo_result else {
            panic!("expected successful Runtime undo result, got {undo_result:?}");
        };
        assert_eq!(result.restored_paths, vec![clean_path.clone()]);
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(result.conflicts[0].path, conflict_path);
        assert_eq!(
            std::fs::read(project_root.join(clean_path.as_str())).unwrap(),
            b"before clean"
        );
        assert_eq!(
            std::fs::read(project_root.join(conflict_path.as_str())).unwrap(),
            b"later human edit"
        );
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
