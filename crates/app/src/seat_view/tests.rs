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
    format!(
        "stream_run={:?}; current_run={:?}; transcript={}",
        view.stream_run,
        view.current_run,
        crate::transcript::tests::diagnostic(view.transcript.read(cx))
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
