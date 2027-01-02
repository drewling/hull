//! The Thinking row: the reasoning summary a model shared, closed until the user opens it.

use super::{TranscriptMessageKey, TranscriptView, div, px, tool_calls::ActivityRow};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::*;

/// Which Thinking row a click opens: a saved message's, or the response still streaming.
#[derive(Clone, Copy)]
pub(in crate::transcript) enum ThinkingRow {
    Saved(TranscriptMessageKey),
    /// `arriving` while the reasoning still streams; `stretched` when it is a step of a stretch,
    /// whose own row then carries the loader.
    Live {
        arriving: bool,
        stretched: bool,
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
    let arriving = matches!(which, ThinkingRow::Live { arriving: true, .. });
    let icon = if matches!(
        which,
        ThinkingRow::Live {
            arriving: true,
            stretched: false
        }
    ) {
        crate::hull_spinner::hull_spinner_for(
            crate::hull_spinner::LoaderMode::Thinking,
            crate::theme::ICON_SIZE,
            true,
            cx,
        )
    } else {
        gpui_component::Icon::new(gpui_kit::assets::IconName::Sparkles)
            .text_color(theme.text_muted)
            .into_any_element()
    };
    let link_owner = weak.clone();
    let live = matches!(which, ThinkingRow::Live { .. });
    let path_context = path_context.cloned();
    let weak = weak.clone();
    let toggle = ActivityRow {
        id: id.clone(),
        icon,
        label: "Thinking".to_owned(),
        problem: 0,
        preview: None,
        trailing: None,
        open,
        running: arriving,
        accessibility_label: format!("{} thinking summary", if open { "Hide" } else { "Show" }),
        tooltip: if open {
            "Hide thinking"
        } else {
            "Show thinking"
        },
    }
    .render(
        move |_, _, cx| {
            // The view or window may already be closed.
            let _released_view = weak.update(cx, |this, cx| this.toggle_thinking(which, cx));
        },
        cx,
    );
    let mut row = div().w_full().flex().flex_col().child(toggle);
    if let (Some(summary), Some(state)) = (summary, state) {
        // Line the text up under the row's title, past the icon.
        let inset =
            crate::theme::spacing::MD + crate::theme::ICON_SIZE + crate::theme::spacing::ICON_GAP;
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
                            live,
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
