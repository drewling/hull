use super::*;
use gpui::{Modifiers, Render, div};
use hull_core::{
    ContentHash, ProjectRelativePath, QueueItemId, RunId, RunState, Scope, SourceRevision,
    ViewAvailability,
};
use hull_runtime::Store;
use hull_runtime::testing::{ScriptedProvider, text_turn};
use hull_runtime::{ProviderId, Route, RouteId};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, ShutdownMode};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::Notify;

struct SeatViewFocusHarness {
    view: Entity<SeatView>,
}

impl Render for SeatViewFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().child(self.view.clone())
    }
}

mod drafts;
mod send;
