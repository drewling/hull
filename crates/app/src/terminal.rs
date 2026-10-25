//! Runtime-backed terminal display surface.
//!
//! This view observes existing sessions only. It never launches a process or
//! owns a PTY. Output is bounded by the Runtime page and control characters are
//! displayed visibly rather than interpreted as terminal escape commands.

use gpui::{
    ClickEvent, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, div, px,
};

use crate::theme::{CONTROL_RADIUS, Theme};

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

#[derive(Clone, Debug)]
pub(crate) struct TerminalPanel {
    pub availability: TerminalAvailability,
    pub output: String,
    pub cleanup_uncertain: bool,
}

fn start_button_label(can_start: bool, starting: bool) -> &'static str {
    if starting {
        "Starting terminal..."
    } else if can_start {
        "Start terminal"
    } else {
        "Take control to start"
    }
}

impl Default for TerminalPanel {
    fn default() -> Self {
        Self {
            availability: TerminalAvailability::Loading,
            output: String::new(),
            cleanup_uncertain: false,
        }
    }
}

pub(crate) fn render(
    panel: &TerminalPanel,
    theme: &Theme,
    can_start: bool,
    starting: bool,
    on_start: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let (title, detail) = match panel.availability {
        TerminalAvailability::Loading => ("Loading terminal", "Checking for an existing session."),
        TerminalAvailability::NoSession => ("No terminal yet", "Open a terminal in this project."),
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
        TerminalAvailability::Failed => (
            "Terminal could not be loaded",
            "The view will retry while this tab is open.",
        ),
    };
    let mut content = div().flex_1().w_full().flex().flex_col().bg(theme.bg);
    if panel.output.is_empty() {
        content = content
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(div().text_size(px(16.)).child(title))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.text_muted)
                    .child(detail),
            );
        if panel.availability == TerminalAvailability::NoSession {
            let label = start_button_label(can_start, starting);
            let mut button = div()
                .id("start-terminal")
                .h(px(30.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.))
                .text_color(if can_start && !starting {
                    theme.text
                } else {
                    theme.text_muted
                })
                .child(label);
            if can_start && !starting {
                button = button.focusable().on_click(on_start);
            }
            content = content.child(button);
        }
    } else {
        content = content
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .px(px(16.))
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(title),
            )
            .child(
                div()
                    .w_full()
                    .px(px(16.))
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(detail),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .px(px(16.))
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(theme.text)
                    .child(panel.output.clone()),
            );
    }
    if panel.cleanup_uncertain {
        content = content.child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(6.))
                .text_size(px(11.))
                .text_color(theme.text_muted)
                .child("Runtime could not confirm terminal process cleanup."),
        );
    }
    content
}

pub(crate) fn visible_output(chunks: impl IntoIterator<Item = Vec<u8>>) -> String {
    let mut output = String::new();
    for chunk in chunks {
        for character in String::from_utf8_lossy(&chunk).chars() {
            match character {
                '\n' | '\r' | '\t' => output.push(character),
                character if character.is_control() => {
                    use std::fmt::Write as _;
                    let _ = write!(output, "\\u{{{:x}}}", character as u32);
                }
                character => output.push(character),
            }
        }
    }
    output
}

pub(crate) fn append_output(output: &mut String, addition: &str) {
    const MAX_OUTPUT_BYTES: usize = 256 * 1024;

    output.push_str(addition);
    if output.len() > MAX_OUTPUT_BYTES {
        let mut trim_to = output.len() - MAX_OUTPUT_BYTES;
        while !output.is_char_boundary(trim_to) {
            trim_to += 1;
        }
        output.drain(..trim_to);
    }
}

#[cfg(test)]
mod tests {
    use super::{append_output, start_button_label, visible_output};

    #[test]
    fn terminal_start_copy_reflects_control_and_pending_state() {
        assert_eq!(start_button_label(false, false), "Take control to start");
        assert_eq!(start_button_label(true, false), "Start terminal");
        assert_eq!(start_button_label(true, true), "Starting terminal...");
    }

    #[test]
    fn terminal_escape_controls_are_visible_not_executed() {
        assert_eq!(
            visible_output([b"hello\x1b[31m red\n".to_vec()]),
            "hello\\u{1b}[31m red\n"
        );
    }

    #[test]
    fn appended_terminal_output_keeps_only_a_bounded_utf8_tail() {
        let mut output = "start 🦀".to_owned();
        append_output(&mut output, &"x".repeat(256 * 1024));

        assert!(output.len() <= 256 * 1024);
        assert!(output.is_char_boundary(0));
        assert!(output.ends_with(&"x".repeat(32)));
    }
}
