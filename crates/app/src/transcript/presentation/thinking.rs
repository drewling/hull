//! The Thinking row: the reasoning summary a model shared, closed until the user opens it.

use super::{TranscriptMessageKey, TranscriptView, div, px, tool_calls::tool_row_button};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;

/// Which Thinking row a click opens: a saved message's, or the response still streaming.
#[derive(Clone, Copy)]
pub(in crate::transcript) enum ThinkingRow {
    Saved(TranscriptMessageKey),
    /// `active` while the reasoning is still arriving and no row above already says so.
    Live {
        active: bool,
    },
}

impl ThinkingRow {
    pub(super) fn id(self) -> String {
        match self {
            Self::Saved(key) => format!("transcript-thinking-{}", key.suffix()),
            Self::Live { .. } => "transcript-thinking-live".to_owned(),
        }
    }
}

pub(in crate::transcript) fn render_thinking_row(
    which: ThinkingRow,
    path_context: Option<&hull_core::MessagePathContext>,
    summary: Option<gpui_kit::base::text::TextView>,
    state: Option<crate::components::DisclosureState>,
    weak: &gpui::WeakEntity<TranscriptView>,
    cx: &gpui::App,
) -> gpui::Div {
    let open = state.is_some_and(crate::components::DisclosureState::is_open);
    let theme = cx.hull_theme();
    let id = which.id();
    let icon = if matches!(which, ThinkingRow::Live { active: true }) {
        crate::hull_spinner::hull_spinner_for(
            crate::hull_spinner::LoaderMode::Thinking,
            crate::theme::ICON_SIZE,
            true,
            cx,
        )
    } else {
        gpui_component::Icon::new(gpui_kit::assets::IconName::Sparkles)
            .size(px(crate::theme::ICON_SIZE))
            .text_color(theme.text_muted)
            .into_any_element()
    };
    let header = div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(crate::theme::spacing::ICON_GAP))
        .child(div().flex_none().child(icon))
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
    let path_context = path_context.cloned();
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
    if let (Some(summary), Some(state)) = (summary, state) {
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
                summary
                    .image_source(crate::transcript::links::suppress_image)
                    .on_link_click(move |url, _, window, cx| {
                        crate::transcript::links::open_link(
                            &link_owner,
                            url,
                            path_context.as_ref(),
                            window,
                            cx,
                        );
                    })
                    .selectable(true)
                    .text_size(px(crate::theme::BODY_SIZE))
                    .text_color(theme.text_muted),
            );
        row = row.child(
            crate::components::DisclosureReveal::new(format!("{id}-reveal"), summary).state(state),
        );
    }
    row
}

impl TranscriptView {
    fn toggle_thinking(&mut self, which: ThinkingRow, cx: &mut gpui::Context<Self>) {
        let index = match which {
            ThinkingRow::Saved(key) => {
                let generation = self.expanded_thinking.toggle(key);
                self.settle_disclosure(
                    move |this| this.expanded_thinking.settle(&key, generation),
                    cx,
                );
                self.rows.iter().position(|row| row.key() == key)
            }
            ThinkingRow::Live { .. } => {
                let generation = self.live_thinking.toggle(());
                self.settle_disclosure(move |this| this.live_thinking.settle(&(), generation), cx);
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
