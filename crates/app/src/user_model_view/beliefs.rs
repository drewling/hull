//! The belief list: one bordered group per dimension, each belief row with
//! its uncertainty, choice count, actions menu, evidence expansion and an
//! inline correction form.

use crate::theme::ActiveHullTheme as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, SharedString, Window, div, prelude::*, px,
};
use gpui_component::ElementExt as _;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable, IconName, Sizable, h_flex};
use hull_core::{
    ConditionalBelief, EvidenceEpisode, EvidenceEpisodeId, EvidenceTrust, ModelDimension,
    UserModelRevision,
};

use super::interaction::{
    BeliefRowId, belief_element_id, choice_count_label, correction_form_belongs_to_belief,
    dimension_name, primary_evidence_for_row,
};
use super::{EvidenceRenderContext, UserModelView};
use crate::hull_row::keyboard_focus_ring;
use crate::runtime_data::user_model::UserModelBundle;
use crate::theme::{BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing};

/// Dimensions in the order the page lists them.
pub(super) const DIMENSIONS: [ModelDimension; 5] = [
    ModelDimension::Priorities,
    ModelDimension::Tradeoffs,
    ModelDimension::Risk,
    ModelDimension::Taste,
    ModelDimension::Communication,
];

pub(super) fn trust_label(trust: EvidenceTrust) -> &'static str {
    match trust {
        EvidenceTrust::ExplicitUser => "You said",
        EvidenceTrust::ObservedUserChoice => "You chose",
        EvidenceTrust::AgentInference => "Hull inferred",
    }
}

impl UserModelView {
    pub(super) fn render_belief_list(
        &self,
        bundle: &UserModelBundle,
        revision: &UserModelRevision,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        *self.show_all_focus.borrow_mut() = None;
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
        let has_beliefs = !revision.beliefs().is_empty();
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
                rows = rows.child(self.render_belief_row(bundle, belief, index, window, cx));
            }
            let section = div().w_full().flex().flex_col().gap(px(spacing::XS)).child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(dimension_name(dimension)),
            );
            let section = if dimension == ModelDimension::Priorities && has_beliefs {
                section.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Confidence is not yet checked."),
                )
            } else {
                section
            };
            list = list.child(section.child(rows));
        }
        list.into_any_element()
    }

    fn render_belief_row(
        &self,
        bundle: &UserModelBundle,
        belief: &ConditionalBelief,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let row_id = BeliefRowId::from_belief(belief);
        let choices = belief.supporting().len() + belief.counterexamples().len();
        let selected = self.selected_belief.as_ref() == Some(&row_id);
        let focused = selected && self.list_focus.is_focused(window);
        let reveal = selected && self.pending_belief_reveal.get();
        let belief_tooltip = belief.belief().to_owned();
        let pending_reveal = self.pending_belief_reveal.clone();
        let scroll_handle = self.scroll_handle.clone();
        let evidence_context = EvidenceRenderContext {
            row_id: &row_id,
            dimension: belief.dimension(),
            index,
        };
        let mut row = theme
            .list_row(
                div()
                    .id(belief_element_id("belief-row", row_id.dimension, index))
                    .debug_selector(|| format!("learned-belief-row-{index}"))
                    .on_prepaint(move |bounds, window, _cx| {
                        if !reveal || !pending_reveal.replace(false) {
                            return;
                        }
                        super::reveal_scroll_bounds(bounds, &scroll_handle, window);
                    })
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
                            .debug_selector(|| format!("learned-belief-header-{index}"))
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
                                            .id(belief_element_id(
                                                "belief-text",
                                                row_id.dimension,
                                                index,
                                            ))
                                            .w_full()
                                            .min_w_0()
                                            .text_size(px(BODY_SIZE))
                                            .truncate()
                                            .tooltip(move |window, cx| {
                                                Tooltip::new(belief_tooltip.clone())
                                                    .build(window, cx)
                                            })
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
                                    .child(choice_count_label(choices))
                                    .child(
                                        self.render_belief_menu(bundle, belief, &row_id, index, cx),
                                    ),
                            ),
                    )
                    .child(self.render_belief_evidence(
                        bundle,
                        belief,
                        &evidence_context,
                        window,
                        cx,
                    )),
                selected,
            )
            .when(focused, |this| this.shadow(vec![keyboard_focus_ring(cx)]));
        if let Some(correction_form) = self.render_belief_correction_form(&row_id, cx) {
            row = row.child(correction_form);
        }
        row.into_any_element()
    }

    fn render_belief_correction_form(
        &self,
        row_id: &BeliefRowId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let episode = row_id
            .primary_evidence()
            .filter(|_| correction_form_belongs_to_belief(self.correcting.as_ref(), row_id))?;
        Some(
            self.render_correction_form(
                "cancel-belief-correction",
                "save-belief-correction",
                episode,
                cx,
            )
            .into_any_element(),
        )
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
                    // The view or window may already be closed.
                    weak.update(cx, |view, cx| {
                        view.expanded_belief = if view.expanded_belief.as_ref() == Some(&row_id) {
                            None
                        } else {
                            Some(row_id.clone())
                        };
                        view.show_all_evidence = None;
                        cx.notify();
                    })
                    .ok();
                }
            };
            let correct = {
                let row_id = row_id.clone();
                let weak = weak.clone();
                move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                    // The view or window may already be closed.
                    weak.update(cx, |view, cx| {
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
                    })
                    .ok();
                }
            };
            let forget = {
                let weak = weak.clone();
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    // The view or window may already be closed.
                    weak.update(cx, |view, cx| {
                        if let Some(source) = first_source {
                            view.forgetting = Some(source);
                            cx.notify();
                        }
                    })
                    .ok();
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

    /// The inline correction form, shared by belief rows and evidence rows.
    pub(super) fn render_correction_form(
        &self,
        cancel_id: &'static str,
        save_id: &'static str,
        episode: EvidenceEpisodeId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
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
                                // The view or window may already be closed.
                                cancel_weak
                                    .update(cx, |view, cx| {
                                        view.cancel_correction(window, cx);
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new(save_id)
                            .label("Save correction")
                            .small()
                            .disabled(busy || empty)
                            .on_click(move |_, _, cx| {
                                // The view or window may already be closed.
                                save_weak
                                    .update(cx, |view, cx| {
                                        view.save_correction(episode, cx);
                                    })
                                    .ok();
                            }),
                    ),
            )
            .into_any_element()
    }
}
