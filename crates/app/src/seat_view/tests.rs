use super::*;
use gpui::{Modifiers, Render, div};
use hull_core::{RunId, RunState, Scope, ViewError};
use hull_runtime::testing::{ScriptedProvider, text_turn};
use hull_runtime::{ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, ShutdownMode};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tempfile::TempDir;
use tokio::sync::Notify;

/// Composer messages reach the toast layer one turn after the render that finds them.
pub(crate) fn settle_toasts(window: &mut gpui::VisualTestContext) {
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    // Let the toast finish entering so its bounds are where a click lands.
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
}

pub(crate) fn provider_recovery_id(view: &SeatView) -> std::rc::Rc<()> {
    view.provider_recovery_id.clone()
}

pub(crate) fn diagnostic(view: &SeatView, cx: &gpui::App) -> String {
    let current_run = match &view.current_run {
        Ok(Some(_)) => "present",
        Ok(None) => "absent",
        Err(_) => "error",
    };
    format!(
        "stream_run_present={}; current_run={current_run}; transcript={}",
        view.stream_run.is_some(),
        crate::transcript::tests::diagnostic(view.transcript.read(cx), None)
    )
}

pub(crate) fn submission_diagnostic(view: &SeatView, cx: &gpui::App) -> String {
    let editor = view.editor.read(cx).value();
    let current_run_state = match &view.current_run {
        Ok(Some(_)) => "present",
        Ok(None) => "absent",
        Err(_) => "error",
    };
    let model_picker_present = view.model_picker.is_some();
    let provider_recovery_blocks_send = view
        .model_picker
        .as_ref()
        .is_none_or(|picker| super::provider_recovery::ready(&view.data, picker.read(cx)))
        && view
            .provider_recovery
            .as_ref()
            .is_some_and(|recovery| recovery.blocks_send || view.provider_recovery_busy);
    let (picker_submission_blocked, picker_first_load_blocked) =
        view.model_picker.as_ref().map_or((false, false), |picker| {
            let picker = picker.read(cx);
            (
                picker.submission_blocker().is_some(),
                picker.first_load_blocker().is_some(),
            )
        });
    format!(
        "sending={}; pending_drafts={}; failed_drafts={}; latest_submitted_run={:?}; editor_nonempty={}; editor_trimmed_empty={}; dictation_active={}; schedule_selected={}; schedule_blocked={}; current_run_state={current_run_state}; model_picker_present={model_picker_present}; picker_submission_blocked={picker_submission_blocked}; picker_first_load_blocked={picker_first_load_blocked}; provider_recovery_blocks_send={}; composer_error_present={}",
        view.composer_sending,
        view.pending_sent_drafts.len(),
        view.failed_sent_drafts.len(),
        view.latest_submitted_run,
        !editor.is_empty(),
        editor.trim().is_empty(),
        view.dictation_active(cx),
        view.schedule_selected,
        view.schedule_block_reason().is_some(),
        provider_recovery_blocks_send,
        view.composer_error.is_some(),
    )
}

pub(crate) fn observe_composer_send(
    view: &Entity<SeatView>,
    cx: &mut gpui::App,
) -> (gpui::Subscription, Arc<AtomicUsize>) {
    let composer = view.read(cx).composer.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let observed_count = Arc::clone(&count);
    let subscription = cx.subscribe(
        &composer,
        move |_, event: &crate::composer_pill::ComposerEvent, _| {
            if matches!(event, crate::composer_pill::ComposerEvent::Send) {
                observed_count.fetch_add(1, Ordering::Relaxed);
            }
        },
    );
    (subscription, count)
}

pub(crate) fn transcript(view: &SeatView) -> Entity<crate::transcript::TranscriptView> {
    view.transcript.clone()
}

/// The current composer text for behavioral tests that must await background draft hydration.
pub(crate) fn composer_value(view: &SeatView, cx: &gpui::App) -> String {
    view.editor.read(cx).value().to_string()
}

pub(super) struct SeatViewFocusHarness {
    pub(super) view: Entity<SeatView>,
}

impl Render for SeatViewFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().child(self.view.clone())
    }
}

/// A seat view inside a `Root`, the host of the toast layer that carries composer messages.
pub(super) fn add_rooted_seat(
    test_cx: &mut gpui::TestAppContext,
    build: impl FnOnce(&mut Window, &mut gpui::App) -> Entity<SeatView>,
) -> (Entity<SeatView>, &mut gpui::VisualTestContext) {
    let (root, window) = test_cx.add_window_view(move |window, cx| {
        let view = build(window, cx);
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let view = window.update(|_, cx| {
        root.read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
            .read(cx)
            .view
            .clone()
    });
    (view, window)
}

pub(crate) mod catalog;
mod commands;
mod drafts;
mod first_page;
mod initial_layout;
mod live_failure;
mod live_questions;
mod queued_take_back;
mod schedule_transcript;
mod send;
mod two_failures;
