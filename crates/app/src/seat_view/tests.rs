use super::*;
use gpui::{Render, div};
use hull_core::{RunId, RunState, ViewAvailability};
use hull_runtime::Store;
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use tempfile::TempDir;

struct SeatViewFocusHarness {
    view: Entity<SeatView>,
}

impl Render for SeatViewFocusHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().child(self.view.clone())
    }
}

#[path = "tests/drafts.rs"]
mod drafts;
#[path = "tests/send.rs"]
mod send;
