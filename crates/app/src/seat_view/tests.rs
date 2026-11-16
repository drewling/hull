use super::*;
use gpui::{Modifiers, Render, div};
use hull_core::{CommandId, RunId, RunState, Scope, ViewError};
use hull_runtime::Store;
use hull_runtime::testing::{ScriptedProvider, text_turn};
use hull_runtime::{ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, ShutdownMode};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::Notify;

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
    format!(
        "sending={}; pending_drafts={}; failed_drafts={}; send_task={}; editor_nonempty={}; composer_error_present={}",
        view.composer_sending,
        view.pending_sent_drafts.len(),
        view.failed_sent_drafts.len(),
        view.message_task.is_some(),
        !view.editor.read(cx).value().is_empty(),
        view.composer_error.is_some(),
    )
}

pub(crate) fn transcript(view: &SeatView) -> Entity<crate::transcript::TranscriptView> {
    view.transcript.clone()
}

struct SeatViewFocusHarness {
    view: Entity<SeatView>,
}

impl Render for SeatViewFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().child(self.view.clone())
    }
}

mod catalog;
mod commands;
mod drafts;
mod first_page;
mod initial_layout;
mod live_failure;
mod live_questions;
mod queued_failure;
mod schedule_transcript;
mod send;
mod two_failures;
mod welcome;
