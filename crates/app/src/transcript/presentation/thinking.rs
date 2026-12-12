//! The Thinking row: the reasoning summary a model shared, closed until the user opens it.

use super::{
    TranscriptMessageKey, TranscriptView, div, px, tool_calls::tool_row_button,
    without_control_and_bidi_keeping_lines,
};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;

/// Which Thinking row a click opens: a saved message's, or the response still streaming.
#[derive(Clone, Copy)]
pub(in crate::transcript) enum ThinkingRow {
    Saved(TranscriptMessageKey),
    Live,
}

impl ThinkingRow {
    fn id(self) -> String {
        match self {
            Self::Saved(key) => format!("transcript-thinking-{}", key.suffix()),
            Self::Live => "transcript-thinking-live".to_owned(),
        }
    }
}

pub(in crate::transcript) fn render_thinking_row(
    which: ThinkingRow,
    summary: &str,
    state: Option<bool>,
    weak: &gpui::WeakEntity<TranscriptView>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let id = which.id();
    let open = state == Some(true);
    let header = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::ICON_GAP))
        .child(
            div().flex_none().child(
                gpui_component::Icon::new(gpui_kit::assets::IconName::Sparkles)
                    .size(px(crate::theme::ICON_SIZE))
                    .text_color(theme.text_muted),
            ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_left()
                .text_size(px(crate::theme::BODY_SIZE))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .child("Thinking"),
        )
        .child(
            div().flex_none().child(
                crate::components::DisclosureChevron::new(
                    gpui::ElementId::Name(format!("{id}-chevron").into()),
                    open,
                    crate::theme::ICON_SIZE,
                )
                .color(theme.text_muted),
            ),
        );
    let link_owner = weak.clone();
    let weak = weak.clone();
    let toggle = tool_row_button(
        id.clone(),
        format!("{} thinking summary", if open { "Hide" } else { "Show" }),
        if open {
            "Hide thinking"
        } else {
            "Show thinking"
        },
        header,
        move |_, _, cx| {
            // The view or window may already be closed.
            let _released_view = weak.update(cx, |this, cx| this.toggle_thinking(which, cx));
        },
    );
    let mut row = div().w_full().flex().flex_col().child(toggle);
    if state.is_some() {
        // Line the text up under the row's title, past the icon.
        let inset = crate::theme::spacing::MD
            + crate::theme::spacing::XS
            + crate::theme::ICON_SIZE
            + crate::theme::spacing::ICON_GAP;
        let summary = div()
            .id(format!("{id}-summary"))
            .debug_selector(|| "transcript-thinking-summary".to_owned())
            .w_full()
            .pl(px(inset))
            .pr(px(crate::theme::spacing::MD))
            .pb(px(crate::theme::spacing::XS))
            .child(
                gpui_kit::base::text::TextView::markdown(
                    format!("{id}-markdown"),
                    without_control_and_bidi_keeping_lines(summary),
                )
                .image_source(crate::transcript::links::suppress_image)
                .on_link_click(move |url, _, window, cx| {
                    crate::transcript::links::open_link(&link_owner, url, None, window, cx);
                })
                .selectable(true)
                .text_size(px(crate::theme::BODY_SIZE))
                .text_color(theme.text_muted),
            );
        row = row.child(
            crate::components::DisclosureReveal::new(format!("{id}-reveal"), summary).open(open),
        );
    }
    row
}

impl TranscriptView {
    fn toggle_thinking(&mut self, which: ThinkingRow, cx: &mut gpui::Context<Self>) {
        let index = match which {
            ThinkingRow::Saved(key) => {
                let close = self.expanded_thinking.toggle(key);
                if let Some(generation) = close {
                    self.remove_closed_disclosure(
                        move |this| this.expanded_thinking.remove_if_closed(&key, generation),
                        cx,
                    );
                }
                self.rows.iter().position(|row| row.key() == key)
            }
            ThinkingRow::Live => {
                let close = self.live_thinking.toggle(());
                if let Some(generation) = close {
                    self.remove_closed_disclosure(
                        move |this| this.live_thinking.remove_if_closed(&(), generation),
                        cx,
                    );
                }
                self.rows.len().checked_sub(1)
            }
        };
        self.list.pause_following_tail();
        if let Some(index) = index {
            self.list.remeasure_items(index..index + 1);
        }
        cx.notify();
    }
}
