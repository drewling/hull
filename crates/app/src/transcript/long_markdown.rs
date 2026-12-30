//! Parsed Markdown for long replies.
//!
//! A Markdown view above this size parses off the main thread, and a row that scrolls out of sight
//! drops its view. Coming back, the row would lay out almost empty until the parse finished and the
//! list would land far from where the reader scrolled. These views live as long as their rows.

use std::{collections::HashMap, rc::Rc};

use gpui::{AppContext as _, Context, Entity, Subscription};
use gpui_kit::base::text::TextViewState;

use super::{TranscriptMessageKey, TranscriptView, presentation};

/// The most text the Markdown view parses during layout.
const PARSED_DURING_LAYOUT: usize = 4 * 1024;

#[derive(Default)]
pub(super) struct LongMarkdown {
    /// The rows these views were made from.
    rows_version: Option<u64>,
    /// By row and the position of the text among the row's Markdown segments.
    pub(super) views: Rc<HashMap<(TranscriptMessageKey, usize), Entity<TextViewState>>>,
    subscriptions: HashMap<(TranscriptMessageKey, usize), Subscription>,
}

impl TranscriptView {
    pub(super) fn sync_long_markdown(&mut self, cx: &mut Context<Self>) {
        if self.long_markdown.rows_version == Some(self.rows_version) {
            return;
        }
        self.long_markdown.rows_version = Some(self.rows_version);
        let mut previous = std::mem::take(Rc::make_mut(&mut self.long_markdown.views));
        let mut subscriptions = std::mem::take(&mut self.long_markdown.subscriptions);
        let mut views = HashMap::new();
        for row in self.rows.iter() {
            let Some(message) = row.message() else {
                continue;
            };
            let key = row.key();
            for (index, source) in presentation::markdown_sources(message)
                .into_iter()
                .enumerate()
            {
                if source.len() <= PARSED_DURING_LAYOUT {
                    continue;
                }
                let view = if let Some(view) = previous.remove(&(key, index)) {
                    view.update(cx, |view, cx| view.set_text(&source, cx));
                    view
                } else {
                    let view = cx.new(|cx| TextViewState::markdown(&source, cx));
                    // A row measured before its parse finished is measured again.
                    let parsed = cx.observe(&view, move |this, _, cx| {
                        if let Some(row) = this.rows.iter().position(|row| row.key() == key) {
                            this.list.remeasure_items(row..row + 1);
                            cx.notify();
                        }
                    });
                    subscriptions.insert((key, index), parsed);
                    view
                };
                views.insert((key, index), view);
            }
        }
        subscriptions.retain(|key, _| views.contains_key(key));
        self.long_markdown.subscriptions = subscriptions;
        self.long_markdown.views = Rc::new(views);
    }
}
