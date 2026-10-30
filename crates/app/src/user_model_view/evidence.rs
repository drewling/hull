//! "Answers and sources": every loaded evidence episode with its date, a
//! Correct and a Forget source action, an expandable detail and the inline
//! correction form.

use std::collections::HashSet;

use gpui::{AnyElement, Context, FontWeight, IntoElement, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex};
use hull_core::{EvidenceEpisode, ModelSourceId};

use super::UserModelView;
use super::beliefs::trust_label;
use crate::shell::runtime_data::user_model::UserModelBundle;
use crate::theme::{LABEL_SIZE, META_SIZE, Theme, spacing};

impl UserModelView {
    pub(super) fn render_evidence_list(
        &self,
        bundle: &UserModelBundle,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let episodes = &bundle.evidence.episodes;
        if episodes.is_empty() {
            let mut items = vec![
                div()
                    .pt(px(spacing::SM))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Answers and sources")
                    .into_any_element(),
            ];
            if bundle.evidence.next.is_none() {
                items.push(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("No evidence recorded.")
                        .into_any_element(),
                );
            } else {
                items.push(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("No evidence on this page.")
                        .into_any_element(),
                );
            }
            return items;
        }
        let superseded = episodes
            .iter()
            .filter_map(EvidenceEpisode::supersedes)
            .collect::<HashSet<_>>();
        let mut items = Vec::with_capacity(episodes.len() + 1);
        items.push(
            div()
                .pt(px(spacing::SM))
                .text_size(px(LABEL_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Answers and sources")
                .into_any_element(),
        );
        for episode in episodes {
            items.push(self.render_evidence_row(
                bundle,
                episode,
                superseded.contains(&episode.id()),
                theme,
                cx,
            ));
        }
        items
    }

    fn render_evidence_row(
        &self,
        bundle: &UserModelBundle,
        episode: &EvidenceEpisode,
        is_superseded: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = episode.id();
        let source = episode.source();
        let busy = self.activity.is_busy();
        let trust = if episode.supersedes().is_some() {
            "You corrected"
        } else {
            trust_label(episode.trust())
        };
        let expanded = self.expanded == Some(id);
        let correcting = self
            .correcting
            .as_ref()
            .is_some_and(|target| target.episode == id && target.belief_row.is_none());
        let expand_weak = cx.entity().downgrade();
        let correct_weak = expand_weak.clone();
        let forget_weak = expand_weak.clone();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .hover(|style| style.bg(theme.hover))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .flex_1()
                            .when(is_superseded, gpui::Styled::line_through)
                            .child(
                                Button::new(format!("episode-{id}"))
                                    .label(format!(
                                        "{trust}: {}",
                                        episode.selection_or_correction()
                                    ))
                                    .small()
                                    .ghost()
                                    .w_full()
                                    .on_click(move |_, _, cx| {
                                        let _ = expand_weak.update(cx, |view, cx| {
                                            view.expanded = if expanded { None } else { Some(id) };
                                            cx.notify();
                                        });
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_faint)
                            .child(crate::format::local_month_day(episode.recorded_at())),
                    )
                    .child(
                        Button::new(format!("correct-{id}"))
                            .label("Correct")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let _ = correct_weak.update(cx, |view, cx| {
                                    view.begin_correction(id, None, window, cx);
                                });
                            }),
                    )
                    .child(
                        Button::new(format!("forget-{id}"))
                            .label("Forget source")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                let _ = forget_weak.update(cx, |view, cx| {
                                    view.forgetting = Some(source);
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .when(expanded, |this| {
                this.child(evidence_detail(bundle, episode, source, theme))
            })
            .when(correcting, |this| {
                this.child(self.render_correction_form(
                    "cancel-correction",
                    "save-correction",
                    id,
                    theme,
                    cx,
                ))
            })
            .into_any_element()
    }
}

/// Situation, options, rationale and source path under an expanded episode.
fn evidence_detail(
    bundle: &UserModelBundle,
    episode: &EvidenceEpisode,
    source: ModelSourceId,
    theme: &Theme,
) -> impl IntoElement {
    let source_label = bundle
        .sources
        .sources
        .iter()
        .find(|item| item.id() == source)
        .map_or_else(
            || "Source unavailable".to_owned(),
            |item| item.revision().path.as_str().to_owned(),
        );
    div()
        .pl(px(spacing::LG))
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(episode.situation().to_owned())
        .when(!episode.options().is_empty(), |this| {
            this.child(format!("Options: {}", episode.options().join(" · ")))
        })
        .when_some(episode.rationale().map(str::to_owned), |this, rationale| {
            this.child(format!("Why: {rationale}"))
        })
        .child(format!("Source: {source_label}"))
        .when(episode.supersedes().is_some(), |this| {
            this.child(div().text_color(theme.status_running).child("Learned"))
        })
}
