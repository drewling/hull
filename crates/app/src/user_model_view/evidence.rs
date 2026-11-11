//! "Answers and sources": every loaded evidence episode with its age, a
//! Correct and a Forget source action, an expandable detail and the inline
//! correction form.

use crate::theme::ActiveHullTheme as _;
use std::collections::HashSet;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, Window, div, prelude::*, px,
};
use gpui_component::ElementExt as _;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable, Sizable, h_flex};
use hull_core::{
    ConditionalBelief, EvidenceEpisode, EvidenceEpisodeId, EvidenceTrust, ModelSourceId,
};
use hull_runtime::{EvidenceEpisodePage, EvidencePageCursor};

use super::beliefs::trust_label;
use super::interaction::{belief_element_id, toggle_belief_evidence_visibility};
use super::{EvidencePageState, EvidenceRenderContext, UserModelView};
use crate::components::{empty_state_note, error_state, loading_state};
use crate::runtime_data::user_model::UserModelBundle;
use crate::theme::{BODY_SIZE, CONTROL_HEIGHT_SM, CONTROL_RADIUS, LABEL_SIZE, META_SIZE, spacing};

/// Evidence lines shown before "Show all".
const EVIDENCE_PREVIEW: usize = 3;

pub(super) fn append_evidence_page<E>(
    current: &mut EvidenceEpisodePage,
    requested: &EvidencePageCursor,
    result: Result<EvidenceEpisodePage, E>,
) -> bool {
    if current.next.as_ref() != Some(requested) {
        return false;
    }
    let Ok(page) = result else {
        return false;
    };
    if page.high_water != requested.high_water {
        return false;
    }
    if let Some(next) = page.next.as_ref() {
        let advances = next
            .after
            .is_some_and(|after| requested.after.is_none_or(|previous| after > previous));
        if next.model != requested.model
            || next.scope != requested.scope
            || next.high_water != requested.high_water
            || !advances
        {
            return false;
        }
    }
    current.episodes.extend(page.episodes);
    current.event_cursor = page.event_cursor;
    current.next = page.next;
    true
}

/// One evidence line under an expanded belief.
struct EvidenceLine {
    id: EvidenceEpisodeId,
    inferred: bool,
    origin: String,
    primary: String,
    secondary: String,
    age: String,
    exact_time: String,
}

fn evidence_age_label(
    id: String,
    age: String,
    exact_time: String,
    nowrap: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .id(id)
        .when(nowrap, |this| this.flex_shrink_0().whitespace_nowrap())
        .text_size(px(META_SIZE))
        .text_color(theme.text_faint)
        .tooltip(move |window, cx| Tooltip::new(exact_time.clone()).build(window, cx))
        .child(age)
}

/// Loaded episodes for `ids`, the user's own words before Hull's inferences.
fn evidence_lines(
    episodes: &[EvidenceEpisode],
    ids: &[EvidenceEpisodeId],
    against: bool,
) -> Vec<EvidenceLine> {
    let mut matching = episodes
        .iter()
        .filter(|episode| ids.contains(&episode.id()))
        .collect::<Vec<_>>();
    matching.sort_by_key(|episode| matches!(episode.trust(), EvidenceTrust::AgentInference));
    matching
        .into_iter()
        .map(|episode| {
            let direction = if against { "Against · " } else { "" };
            let mut secondary = episode.situation().to_owned();
            if let Some(rationale) = episode.rationale() {
                secondary.push_str(" · Why: ");
                secondary.push_str(rationale);
            }
            EvidenceLine {
                id: episode.id(),
                inferred: matches!(episode.trust(), EvidenceTrust::AgentInference),
                origin: if episode.supersedes().is_some() {
                    "Corrected by you".to_owned()
                } else {
                    trust_label(episode.trust()).to_owned()
                },
                primary: format!("{direction}{}", episode.selection_or_correction()),
                secondary,
                age: crate::format::relative_age_since(episode.recorded_at()),
                exact_time: crate::format::local_month_day_time(episode.recorded_at()),
            }
        })
        .collect()
}

impl UserModelView {
    pub(super) fn render_evidence_list(
        &self,
        bundle: &UserModelBundle,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.hull_theme();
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
                items.push(empty_state_note("No evidence recorded.", cx).into_any_element());
            } else {
                items.push(empty_state_note("No evidence on this page.", cx).into_any_element());
            }
            if let Some(pagination) = self.render_evidence_pagination(cx) {
                items.push(pagination);
            }
            return items;
        }
        let superseded = episodes
            .iter()
            .filter_map(EvidenceEpisode::supersedes)
            .collect::<HashSet<_>>();
        let mut items = Vec::with_capacity(episodes.len() + 2);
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
                cx,
            ));
        }
        if let Some(pagination) = self.render_evidence_pagination(cx) {
            items.push(pagination);
        }
        items
    }

    fn render_evidence_pagination(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let has_more = self
            .bundle
            .as_ref()
            .is_some_and(|bundle| bundle.evidence.next.is_some());
        if !has_more {
            return None;
        }
        let control = if self.evidence_page == EvidencePageState::Loading {
            loading_state("Loading more evidence…", cx).into_any_element()
        } else if self.evidence_page == EvidencePageState::Failed {
            error_state(
                "user-model-evidence-page-retry",
                "Couldn't load more evidence.",
                self.loading,
                cx.listener(|view, _, _, cx| view.load_more_evidence(cx)),
                cx,
            )
            .into_any_element()
        } else {
            Button::new("user-model-evidence-next-button")
                .debug_selector(|| "user-model-evidence-next-button".to_owned())
                .label("Load more evidence")
                .small()
                .outline()
                .disabled(self.loading || self.activity.is_busy())
                .on_click(cx.listener(|view, _, _, cx| view.load_more_evidence(cx)))
                .into_any_element()
        };
        Some(
            h_flex()
                .id("user-model-evidence-next-anchor")
                .debug_selector(|| "user-model-evidence-next-anchor".to_owned())
                .w_full()
                .justify_start()
                .mt(px(spacing::XS))
                .child(control)
                .into_any_element(),
        )
    }

    fn render_evidence_row(
        &self,
        bundle: &UserModelBundle,
        episode: &EvidenceEpisode,
        is_superseded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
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
        let age = crate::format::relative_age_since(episode.recorded_at());
        let exact_time = crate::format::local_month_day_time(episode.recorded_at());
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
                                        // The view or window may already be closed.
                                        expand_weak
                                            .update(cx, |view, cx| {
                                                view.expanded =
                                                    if expanded { None } else { Some(id) };
                                                cx.notify();
                                            })
                                            .ok();
                                    }),
                            ),
                    )
                    .child(evidence_age_label(
                        format!("episode-age-{id}"),
                        age,
                        exact_time,
                        false,
                        cx,
                    ))
                    .child(
                        Button::new(format!("correct-{id}"))
                            .label("Correct")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                // The view or window may already be closed.
                                correct_weak
                                    .update(cx, |view, cx| {
                                        view.begin_correction(id, None, window, cx);
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new(format!("forget-{id}"))
                            .label("Forget source")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                // The view or window may already be closed.
                                forget_weak
                                    .update(cx, |view, cx| {
                                        view.forgetting = Some(source);
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    ),
            )
            .when(expanded, |this| {
                this.child(evidence_detail(bundle, episode, source, cx))
            })
            .when(correcting, |this| {
                this.child(self.render_correction_form(
                    "cancel-correction",
                    "save-correction",
                    id,
                    cx,
                ))
            })
            .into_any_element()
    }

    pub(super) fn render_belief_evidence(
        &self,
        bundle: &UserModelBundle,
        belief: &ConditionalBelief,
        context: &EvidenceRenderContext<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let container = div().id(belief_element_id(
            "belief-expansion",
            context.dimension,
            context.index,
        ));
        if self.expanded_belief.as_ref() != Some(context.row_id) {
            return container;
        }

        let episodes = &bundle.evidence.episodes;
        let mut lines = evidence_lines(episodes, belief.supporting(), false);
        lines.extend(evidence_lines(episodes, belief.counterexamples(), true));
        let mut expansion = container
            .pl(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(BODY_SIZE))
                    .text_color(cx.hull_theme().text)
                    .child(belief.belief().to_owned()),
            );
        if lines.is_empty() {
            return expansion.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child(if episodes.is_empty() && bundle.evidence.next.is_none() {
                        "No evidence recorded."
                    } else {
                        "The referenced choices are outside the loaded evidence page."
                    }),
            );
        }

        let total = lines.len();
        let show_all = self.show_all_evidence.as_ref() == Some(context.row_id);
        let visible = if show_all {
            total
        } else {
            total.min(EVIDENCE_PREVIEW)
        };
        for line in lines.into_iter().take(visible) {
            expansion = expansion.child(render_belief_evidence_line(line, cx));
        }
        if total > EVIDENCE_PREVIEW {
            expansion = expansion
                .child(self.render_evidence_expand_button(context, total, show_all, window, cx));
        }
        expansion
    }

    fn render_evidence_expand_button(
        &self,
        context: &EvidenceRenderContext<'_>,
        total: usize,
        show_all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let row_id = context.row_id.clone();
        let button_id = belief_element_id("belief-show-all", context.dimension, context.index);
        let button_focus = window
            .use_keyed_state(button_id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        *self.show_all_focus.borrow_mut() = Some((row_id.clone(), button_focus.clone()));
        let label = if show_all {
            "Show fewer".to_owned()
        } else {
            format!("Show all {total}")
        };
        let scroll_handle = self.scroll_handle.clone();
        let pending_reveal = self.pending_show_all_reveal.clone();
        h_flex()
            .id(belief_element_id(
                "belief-show-all-anchor",
                context.dimension,
                context.index,
            ))
            .debug_selector(|| format!("learned-show-all-{}", context.index))
            .on_prepaint(move |bounds, window, _cx| {
                if !pending_reveal.replace(false) || !button_focus.is_focused(window) {
                    return;
                }
                super::reveal_scroll_bounds(bounds, &scroll_handle, window);
            })
            .w_full()
            .justify_start()
            .child(
                Button::new(button_id)
                    .label(label.clone())
                    .accessibility_label(label)
                    .toggled(show_all)
                    .tab_stop(true)
                    .small()
                    .ghost()
                    .focus_visible(|style| style.border_2().border_color(cx.hull_theme().focus))
                    .h(px(CONTROL_HEIGHT_SM))
                    .px(px(spacing::SM))
                    .on_click(move |_, _, cx| {
                        // The view or window may already be closed.
                        weak.update(cx, |view, cx| {
                            view.show_all_evidence = toggle_belief_evidence_visibility(
                                view.show_all_evidence.as_ref(),
                                &row_id,
                            );
                            cx.notify();
                        })
                        .ok();
                    }),
            )
    }
}

fn render_belief_evidence_line(line: EvidenceLine, cx: &gpui::App) -> AnyElement {
    let theme = cx.hull_theme();
    let id = line.id;
    let age = line.age;
    let exact_time = line.exact_time;
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .min_w_0()
                        .px(px(spacing::XS))
                        .py(px(spacing::XXXS))
                        .rounded(px(CONTROL_RADIUS))
                        .bg(theme.surface)
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(line.origin),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text)
                        .truncate()
                        .child(line.primary),
                )
                .child(evidence_age_label(
                    format!("belief-evidence-age-{id}"),
                    age,
                    exact_time,
                    true,
                    cx,
                )),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(if line.inferred {
                    theme.text_faint
                } else {
                    theme.text_muted
                })
                .truncate()
                .child(line.secondary),
        )
        .into_any_element()
}

/// Situation, options, rationale and source path under an expanded episode.
fn evidence_detail(
    bundle: &UserModelBundle,
    episode: &EvidenceEpisode,
    source: ModelSourceId,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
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
