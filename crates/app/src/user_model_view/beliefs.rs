//! The belief list: one bordered group per dimension, each belief row with
//! its uncertainty, choice count, actions menu, evidence expansion and an
//! inline correction form.

use std::fmt::Write as _;

use gpui::{AnyElement, Context, IntoElement, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::{Disableable, IconName, Sizable, h_flex};
use hull_core::{
    BeliefUncertainty, ConditionalBelief, EvidenceEpisode, EvidenceEpisodeId, EvidenceTrust,
    ModelDimension, UserModelRevision,
};

use super::UserModelView;
use super::interaction::{
    BeliefRowId, belief_element_id, choice_count_label, correction_form_belongs_to_belief,
    dimension_name, primary_evidence_for_row, toggle_belief_evidence_visibility,
};
use crate::hull_row::keyboard_focus_ring;
use crate::shell::runtime_data::user_model::UserModelBundle;
use crate::theme::{
    BODY_SIZE, CONTROL_HEIGHT_SM, CONTROL_RADIUS, META_SIZE, SURFACE_RADIUS, Theme, spacing,
};

/// Dimensions in the order the page lists them.
pub(super) const DIMENSIONS: [ModelDimension; 5] = [
    ModelDimension::Priorities,
    ModelDimension::Tradeoffs,
    ModelDimension::Risk,
    ModelDimension::Taste,
    ModelDimension::Communication,
];

/// Evidence lines shown before "Show all".
const EVIDENCE_PREVIEW: usize = 3;

/// One evidence line under an expanded belief.
struct EvidenceLine {
    inferred: bool,
    origin: String,
    primary: String,
    secondary: String,
    date: String,
}

pub(super) fn confidence_label(_uncertainty: BeliefUncertainty) -> &'static str {
    "Not yet checked"
}

pub(super) fn trust_label(trust: EvidenceTrust) -> &'static str {
    match trust {
        EvidenceTrust::ExplicitUser => "You said",
        EvidenceTrust::ObservedUserChoice => "You chose",
        EvidenceTrust::ImportedAttributed => "Imported",
        EvidenceTrust::AgentInference => "Hull inferred",
    }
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
                let _ = write!(secondary, " · Why: {rationale}");
            }
            EvidenceLine {
                inferred: matches!(episode.trust(), EvidenceTrust::AgentInference),
                origin: if episode.supersedes().is_some() {
                    "Corrected by you".to_owned()
                } else {
                    trust_label(episode.trust()).to_owned()
                },
                primary: format!("{direction}{}", episode.selection_or_correction()),
                secondary,
                date: crate::format::local_month_day(episode.recorded_at()),
            }
        })
        .collect()
}

impl UserModelView {
    pub(super) fn render_belief_list(
        &self,
        bundle: &UserModelBundle,
        revision: &UserModelRevision,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .track_focus(&self.list_focus)
            .tab_stop(true)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.handle_correction_key(event, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.handle_belief_key(event, window, cx);
            }));
        for dimension in DIMENSIONS {
            let beliefs = revision
                .beliefs()
                .iter()
                .filter(|belief| belief.dimension() == dimension)
                .collect::<Vec<_>>();
            let mut rows = div()
                .w_full()
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(SURFACE_RADIUS))
                .overflow_hidden();
            if beliefs.is_empty() {
                rows = rows.child(
                    div()
                        .w_full()
                        .p(px(spacing::SM))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(
                            "Not enough choices yet. Hull learns this as you answer and correct.",
                        ),
                );
            }
            for (index, belief) in beliefs.into_iter().enumerate() {
                rows = rows.child(self.render_belief_row(bundle, belief, index, theme, window, cx));
            }
            list = list.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(dimension_name(dimension)),
                    )
                    .child(rows),
            );
        }
        list.into_any_element()
    }

    fn render_belief_row(
        &self,
        bundle: &UserModelBundle,
        belief: &ConditionalBelief,
        index: usize,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_id = BeliefRowId::from_belief(belief);
        let choices = belief.supporting().len() + belief.counterexamples().len();
        let selected = self.selected_belief.as_ref() == Some(&row_id);
        let uncertainty = confidence_label(belief.uncertainty());
        let focused = selected && self.list_focus.is_focused(window);
        let mut row = theme
            .list_row(
                div()
                    .id(belief_element_id("belief-row", row_id.dimension, index))
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .p(px(spacing::SM))
                    .when(index > 0, |this| {
                        this.border_t_1().border_color(theme.border)
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(spacing::SM))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(spacing::XS))
                                    .child(
                                        div()
                                            .text_size(px(BODY_SIZE))
                                            .child(belief.belief().to_owned()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(META_SIZE))
                                            .text_color(theme.text_muted)
                                            .child(belief.condition().to_owned()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(spacing::XS))
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
                                    .child(
                                        div()
                                            .px(px(spacing::XS))
                                            .py(px(spacing::XXXS))
                                            .rounded(px(CONTROL_RADIUS))
                                            .bg(theme.surface)
                                            .child(uncertainty),
                                    )
                                    .child(choice_count_label(choices))
                                    .child(
                                        self.render_belief_menu(bundle, belief, &row_id, index, cx),
                                    ),
                            ),
                    )
                    .child(self.render_belief_evidence(bundle, belief, &row_id, index, theme, cx)),
                selected,
            )
            .when(focused, |this| {
                this.shadow(vec![keyboard_focus_ring(theme)])
            });
        if let Some(episode) = row_id
            .primary_evidence()
            .filter(|_| correction_form_belongs_to_belief(self.correcting.as_ref(), &row_id))
        {
            row = row.child(self.render_correction_form(
                "cancel-belief-correction",
                "save-belief-correction",
                episode,
                theme,
                cx,
            ));
        }
        row.into_any_element()
    }

    fn render_belief_menu(
        &self,
        bundle: &UserModelBundle,
        belief: &ConditionalBelief,
        row_id: &BeliefRowId,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let expanded = self.expanded_belief.as_ref() == Some(row_id);
        let busy = self.activity.is_busy();
        let first_episode = row_id.primary_evidence();
        let first_source = first_episode.and_then(|id| {
            bundle
                .evidence
                .episodes
                .iter()
                .find(|episode| episode.id() == id)
                .map(EvidenceEpisode::source)
        });
        let weak = cx.entity().downgrade();
        let row_id = row_id.clone();
        Button::new(belief_element_id(
            "belief-actions",
            belief.dimension(),
            index,
        ))
        .icon(IconName::Ellipsis)
        .small()
        .ghost()
        .tooltip("Belief actions")
        .accessibility_label("Belief actions")
        .tab_stop(false)
        .dropdown_menu(move |menu, _, _| {
            let toggle = {
                let row_id = row_id.clone();
                let weak = weak.clone();
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let _ = weak.update(cx, |view, cx| {
                        view.expanded_belief = if view.expanded_belief.as_ref() == Some(&row_id) {
                            None
                        } else {
                            Some(row_id.clone())
                        };
                        view.show_all_evidence = None;
                        cx.notify();
                    });
                }
            };
            let correct = {
                let row_id = row_id.clone();
                let weak = weak.clone();
                move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                    let _ = weak.update(cx, |view, cx| {
                        let id = view
                            .bundle
                            .as_ref()
                            .and_then(|bundle| bundle.snapshot.active_revision.as_ref())
                            .and_then(|revision| {
                                primary_evidence_for_row(revision.beliefs(), &row_id)
                            });
                        if let Some(id) = id {
                            view.begin_correction(id, Some(row_id.clone()), window, cx);
                        }
                    });
                }
            };
            let forget = {
                let weak = weak.clone();
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(source) = first_source {
                            view.forgetting = Some(source);
                            cx.notify();
                        }
                    });
                }
            };
            menu.item(
                PopupMenuItem::new(if expanded {
                    "Hide evidence"
                } else {
                    "Show evidence"
                })
                .on_click(toggle),
            )
            .item(
                PopupMenuItem::new("Correct belief")
                    .disabled(first_episode.is_none() || busy)
                    .on_click(correct),
            )
            .item(
                PopupMenuItem::new("Forget source")
                    .disabled(first_episode.is_none() || busy)
                    .on_click(forget),
            )
        })
    }

    fn render_belief_evidence(
        &self,
        bundle: &UserModelBundle,
        belief: &ConditionalBelief,
        row_id: &BeliefRowId,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dimension = belief.dimension();
        let container = div().id(belief_element_id("belief-expansion", dimension, index));
        if self.expanded_belief.as_ref() != Some(row_id) {
            return container;
        }
        let episodes = &bundle.evidence.episodes;
        let mut lines = evidence_lines(episodes, belief.supporting(), false);
        lines.extend(evidence_lines(episodes, belief.counterexamples(), true));
        if lines.is_empty() {
            return container.child(
                div()
                    .pl(px(spacing::LG))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(if episodes.is_empty() && bundle.evidence.next.is_none() {
                        "No evidence recorded."
                    } else {
                        "The referenced choices are outside the loaded evidence page."
                    }),
            );
        }
        let total = lines.len();
        let show_all = self.show_all_evidence.as_ref() == Some(row_id);
        let visible = if show_all {
            total
        } else {
            total.min(EVIDENCE_PREVIEW)
        };
        let mut expansion = container
            .pl(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS));
        for line in lines.into_iter().take(visible) {
            expansion = expansion.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXXS))
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(spacing::XS))
                            .child(
                                div()
                                    .shrink_0()
                                    .px(px(spacing::XS))
                                    .py(px(spacing::XXXS))
                                    .rounded(px(CONTROL_RADIUS))
                                    .bg(theme.surface)
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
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
                            .child(
                                div()
                                    .shrink_0()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_faint)
                                    .child(line.date),
                            ),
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
                    ),
            );
        }
        if total > EVIDENCE_PREVIEW {
            let weak = cx.entity().downgrade();
            let row_id = row_id.clone();
            let label = if show_all {
                "Show fewer".to_owned()
            } else {
                format!("Show all {total}")
            };
            expansion = expansion.child(
                h_flex().w_full().justify_start().child(
                    Button::new(belief_element_id("belief-show-all", dimension, index))
                        .label(label.clone())
                        .accessibility_label(label)
                        .toggled(show_all)
                        .tab_stop(true)
                        .small()
                        .ghost()
                        .focus_visible(|style| style.border_2().border_color(theme.focus))
                        .h(px(CONTROL_HEIGHT_SM))
                        .px(px(spacing::SM))
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.show_all_evidence = toggle_belief_evidence_visibility(
                                    view.show_all_evidence.as_ref(),
                                    &row_id,
                                );
                                cx.notify();
                            });
                        }),
                ),
            );
        }
        expansion
    }

    /// The inline correction form, shared by belief rows and evidence rows.
    pub(super) fn render_correction_form(
        &self,
        cancel_id: &'static str,
        save_id: &'static str,
        episode: EvidenceEpisodeId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.activity.is_busy();
        let empty = self.correction_input.read(cx).value().trim().is_empty();
        let cancel_weak = cx.entity().downgrade();
        let save_weak = cancel_weak.clone();
        div()
            .pl(px(spacing::LG))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(Input::new(&self.correction_input).w_full())
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(SharedString::new_static("Press Enter or ⌘+Enter to save.")),
            )
            .child(Input::new(&self.why_input).w_full())
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(spacing::XS))
                    .child(
                        Button::new(cancel_id)
                            .label("Cancel")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let _ = cancel_weak.update(cx, |view, cx| {
                                    view.cancel_correction(window, cx);
                                });
                            }),
                    )
                    .child(
                        Button::new(save_id)
                            .label("Save correction")
                            .small()
                            .disabled(busy || empty)
                            .on_click(move |_, _, cx| {
                                let _ = save_weak.update(cx, |view, cx| {
                                    view.save_correction(episode, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }
}
