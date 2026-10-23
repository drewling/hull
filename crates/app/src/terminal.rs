//! Runtime-backed terminal display surface.
//!
//! This view observes existing sessions only. It never launches a process or
//! owns a PTY. Until the Runtime terminal facade is available, the adapter
//! distinguishes that unavailable capability from an empty live session.

use gpui::{IntoElement, ParentElement, Styled, div, px};

use crate::theme::Theme;

#[allow(dead_code)] // Runtime terminal projections will populate these states incrementally.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalAvailability {
    Loading,
    NoSession,
    Live,
    Ended,
    RetentionGap,
    Unavailable,
    Failed,
}

pub(crate) fn render_state(state: TerminalAvailability, theme: &Theme) -> impl IntoElement {
    let (title, detail) = match state {
        TerminalAvailability::Loading => ("Loading terminal", "Checking for an existing session."),
        TerminalAvailability::NoSession => (
            "No terminal session",
            "Starting a terminal requires an explicit Runtime action.",
        ),
        TerminalAvailability::Live => ("Terminal is running", "No output is available yet."),
        TerminalAvailability::Ended => {
            ("Terminal session ended", "The final output is shown above.")
        }
        TerminalAvailability::RetentionGap => (
            "Some terminal output is unavailable",
            "The retained output does not include this earlier range.",
        ),
        TerminalAvailability::Unavailable => (
            "Terminal unavailable",
            "This Runtime does not provide terminal transport yet.",
        ),
        TerminalAvailability::Failed => {
            ("Terminal could not be loaded", "Retry the terminal read.")
        }
    };
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(div().text_size(px(16.)).child(title))
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme.text_muted)
                .child(detail),
        )
}
