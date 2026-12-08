use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, prelude::*, px,
};
use gpui_kit::TestSupportExt;

use super::{
    ContentBlock, Role, TaskId, TranscriptMessageKey, TranscriptRow, TranscriptView, presentation,
};
use crate::theme::{ActiveHullTheme as _, LABEL_SIZE, META_SIZE, spacing};

const RAIL_INSET: f32 = 16.0;
const RAIL_WIDTH: f32 = 18.0;
const RAIL_HIT_WIDTH: f32 = 28.0;
pub(super) const RAIL_GUTTER: f32 = RAIL_INSET + RAIL_HIT_WIDTH + spacing::XS;
const MARK_HEIGHT: f32 = 1.0;
const MARK_PITCH: f32 = 5.0;
const MARK_WIDTH: f32 = 8.0;
const PREVIEW_OFFSET: f32 = 28.0;
const PREVIEW_WIDTH: f32 = 262.0;
const PREVIEW_HEIGHT: f32 = 54.0;
const PREVIEW_PROMPT_LINE: f32 = 15.0;
const PREVIEW_REPLY_LINE: f32 = 13.0;
const HOVER_WIDTHS: [f32; 5] = [RAIL_WIDTH, 15.95, 11.0, 7.0, 5.5];
const HOVER_OPACITIES: [f32; 5] = [1.0, 0.89, 0.625, 0.36, 0.25];

gpui::actions!(
    turn_navigator,
    [PreviousTurn, NextTurn, FirstTurn, LastTurn, RevealTurn]
);

pub(crate) fn navigator_bindings() -> [gpui::KeyBinding; 8] {
    [
        gpui::KeyBinding::new("up", PreviousTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("left", PreviousTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("down", NextTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("right", NextTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("home", FirstTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("end", LastTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("enter", RevealTurn, Some("TurnNavigator")),
        gpui::KeyBinding::new("space", RevealTurn, Some("TurnNavigator")),
    ]
}

enum TurnNavigation {
    Previous,
    Next,
    First,
    Last,
    Reveal,
}

struct Turn {
    key: TranscriptMessageKey,
    row: usize,
    prompt: String,
    reply: Option<String>,
}

fn turns(rows: &[TranscriptRow]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if !matches!(row.message().role(), Role::User | Role::Assistant)
            || row
                .message()
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolCall(_)))
        {
            continue;
        }
        let Some((_, text)) = presentation::transcript_display_message(row.message()) else {
            continue;
        };
        let text = presentation::without_control_and_bidi(&text);
        if text.trim().is_empty() {
            continue;
        }
        match row.message().role() {
            Role::User => turns.push(Turn {
                key: row.key(),
                row: index,
                prompt: text.chars().take(120).collect(),
                reply: None,
            }),
            Role::Assistant => {
                if let Some(turn) = turns
                    .last_mut()
                    .filter(|turn| turn.key.run() == row.run && turn.reply.is_none())
                {
                    turn.reply = Some(text.chars().take(120).collect());
                }
            }
            _ => {}
        }
    }
    turns
}

/// Everything the turn rail remembers between frames; reset selection with the transcript.
pub(super) struct NavigatorState {
    pub(super) focus: gpui::FocusHandle,
    pub(super) scroll: gpui::UniformListScrollHandle,
    pub(super) selection: Option<TranscriptMessageKey>,
    pub(super) selected_index: Option<usize>,
    pub(super) hover: Option<TranscriptMessageKey>,
    pub(super) viewport: Option<TranscriptMessageKey>,
}

impl NavigatorState {
    pub(super) fn new(cx: &mut gpui::Context<TranscriptView>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            scroll: gpui::UniformListScrollHandle::default(),
            selection: None,
            selected_index: None,
            hover: None,
            viewport: None,
        }
    }
}

impl TranscriptView {
    /// Index of the turn the viewport top is inside, or the first turn above it.
    fn turn_at_top(&self, turns: &[Turn]) -> Option<usize> {
        let top = self.list.logical_scroll_top().item_ix;
        turns.iter().rposition(|turn| turn.row <= top)
    }

    /// The turn the viewport is inside; scrolling compares it to the rail's cached value.
    pub(super) fn navigator_viewport(&self) -> Option<TranscriptMessageKey> {
        let turns = turns(&self.rows);
        self.turn_at_top(&turns)
            .and_then(|index| turns.get(index))
            .map(|turn| turn.key)
    }

    /// Scrolls to the prompt a handoff created, now or when the page holding it loads.
    pub(crate) fn reveal_prompt(&mut self, task: TaskId, cx: &mut Context<Self>) {
        self.pending_reveal = Some(task);
        self.reveal_pending_prompt(cx);
    }

    // ponytail: only loaded pages are searched; a handoff older than them leaves the view at
    // the latest turn.
    pub(super) fn reveal_pending_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.pending_reveal else {
            return;
        };
        let Some(index) = self.rows.iter().position(|row| {
            matches!(row.key(), TranscriptMessageKey::Prompt { task: prompt, .. } if prompt == task)
        }) else {
            return;
        };
        self.pending_reveal = None;
        self.list.pause_following_tail();
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.reveal_item(self, index, cx);
        cx.notify();
    }

    fn jump_to_turn(&mut self, key: TranscriptMessageKey, cx: &mut Context<Self>) -> bool {
        let Some(index) = self
            .rows
            .iter()
            .position(|row| row.key() == key && row.message().role() == Role::User)
        else {
            return false;
        };
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.reveal_item(self, index, cx);
        self.navigator.selection = Some(key);
        cx.notify();
        true
    }

    fn navigate_turn(&mut self, navigation: TurnNavigation, cx: &mut Context<Self>) {
        let turns = turns(&self.rows);
        if turns.is_empty() {
            return;
        }
        let current = self
            .navigator
            .selection
            .and_then(|selected| turns.iter().position(|turn| turn.key == selected))
            .unwrap_or_else(|| self.turn_at_top(&turns).unwrap_or(0));
        let next = match navigation {
            TurnNavigation::Previous => current.saturating_sub(1),
            TurnNavigation::Next => (current + 1).min(turns.len() - 1),
            TurnNavigation::First => 0,
            TurnNavigation::Last => turns.len() - 1,
            TurnNavigation::Reveal => {
                if let Some(turn) = turns.get(current) {
                    self.jump_to_turn(turn.key, cx);
                }
                return;
            }
        };
        self.navigator.selection = turns.get(next).map(|turn| turn.key);
        self.navigator
            .scroll
            .scroll_to_item(next, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    fn turn_marks(
        &self,
        turns: &[Turn],
        active: Option<TranscriptMessageKey>,
        cx: &mut Context<Self>,
    ) -> gpui::UniformList {
        let theme = cx.hull_theme();
        let keys = turns.iter().map(|turn| turn.key).collect::<Vec<_>>();
        let hovered = active;
        let hovered_index = hovered.and_then(|key| keys.iter().position(|item| *item == key));
        let weak = cx.entity().downgrade();
        gpui::uniform_list("turn-navigator-marks", keys.len(), move |range, _, _| {
            range
                .filter_map(|index| {
                    keys.get(index)
                        .copied()
                        .map(|key| Self::turn_mark(index, key, hovered_index, &weak, theme))
                })
                .collect::<Vec<_>>()
        })
        .w_full()
        .h_full()
        .track_scroll(&self.navigator.scroll)
    }

    fn turn_mark(
        index: usize,
        key: TranscriptMessageKey,
        hovered_index: Option<usize>,
        owner: &gpui::WeakEntity<Self>,
        theme: crate::theme::Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let hover_owner = owner.clone();
        let click_owner = owner.clone();
        let distance = hovered_index.map(|hover| hover.abs_diff(index));
        let width = distance
            .and_then(|distance| HOVER_WIDTHS.get(distance))
            .copied()
            .unwrap_or(if hovered_index.is_some() {
                spacing::XXS
            } else {
                MARK_WIDTH
            });
        let opacity = distance
            .and_then(|distance| HOVER_OPACITIES.get(distance))
            .copied()
            .unwrap_or(0.25);
        div()
            .id(format!("turn-{}", key.suffix()))
            .w_full()
            .h(px(MARK_PITCH))
            .cursor_pointer()
            .active(|style| style.opacity(0.7))
            .flex()
            .items_center()
            .justify_start()
            .on_hover(move |hovered: &bool, _, cx| {
                hover_owner
                    .update(cx, |this, cx| {
                        let next = if *hovered {
                            Some(key)
                        } else {
                            this.navigator.hover.filter(|hover| *hover != key)
                        };
                        if this.navigator.hover != next {
                            this.navigator.hover = next;
                            cx.notify();
                        }
                    })
                    .ok();
            })
            .on_click(move |_, window, cx| {
                click_owner
                    .update(cx, |this, cx| {
                        if this.jump_to_turn(key, cx) {
                            this.navigator.focus.focus(window, cx);
                        }
                    })
                    .ok();
            })
            .child(
                div()
                    .w(px(width))
                    .h(px(MARK_HEIGHT))
                    .bg(theme.text.opacity(opacity)),
            )
    }

    fn turn_preview(&self, index: usize, turn: &Turn, cx: &gpui::App) -> impl IntoElement {
        let theme = cx.hull_theme();
        let scroll = self.navigator.scroll.0.borrow().base_handle.clone();
        let available_height =
            self.list.viewport_bounds().size.height - px(spacing::MD * 2.0 + PREVIEW_HEIGHT);
        let preview_top = (px(MARK_PITCH * index as f32) + scroll.offset().y)
            .max(gpui::Pixels::ZERO)
            .min(available_height.max(gpui::Pixels::ZERO));
        crate::components::raised_surface(theme)
            .id("turn-navigator-preview")
            .role(gpui::Role::Group)
            .aria_label(turn.reply.as_ref().map_or_else(
                || format!("Turn: {}", turn.prompt),
                |reply| format!("Turn: {}. Reply: {reply}", turn.prompt),
            ))
            .absolute()
            .left(px(PREVIEW_OFFSET))
            .top(preview_top)
            .w(px(PREVIEW_WIDTH))
            .h(px(PREVIEW_HEIGHT))
            .px(px(spacing::SM))
            .py(px(spacing::XS + spacing::XXXS))
            .flex()
            .flex_col()
            .gap(px(spacing::XXS))
            .shadow_md()
            .text_size(px(META_SIZE))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .line_height(px(PREVIEW_PROMPT_LINE))
                    .child(turn.prompt.clone()),
            )
            .when_some(turn.reply.clone(), |card, reply| {
                card.child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(LABEL_SIZE))
                        .line_height(px(PREVIEW_REPLY_LINE))
                        .text_color(theme.text_muted)
                        .child(reply),
                )
            })
            .test_support()
    }

    fn turn_rail(
        &self,
        turns: &[Turn],
        label: String,
        preview_key: Option<TranscriptMessageKey>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let marks = self.turn_marks(turns, preview_key, cx);
        div()
            .id("turn-navigator")
            .key_context("TurnNavigator")
            .role(gpui::Role::Group)
            .aria_label(label)
            .track_focus(&self.navigator.focus)
            .tab_stop(true)
            .w(px(RAIL_HIT_WIDTH))
            .h(px(MARK_PITCH * turns.len() as f32))
            .max_h_full()
            .focus_visible(crate::theme::inset_focus_ring(cx))
            .child(marks)
            .on_action(cx.listener(|this, _: &PreviousTurn, _, cx| {
                this.navigate_turn(TurnNavigation::Previous, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTurn, _, cx| {
                this.navigate_turn(TurnNavigation::Next, cx);
            }))
            .on_action(cx.listener(|this, _: &FirstTurn, _, cx| {
                this.navigate_turn(TurnNavigation::First, cx);
            }))
            .on_action(cx.listener(|this, _: &LastTurn, _, cx| {
                this.navigate_turn(TurnNavigation::Last, cx);
            }))
            .on_action(cx.listener(|this, _: &RevealTurn, _, cx| {
                this.navigate_turn(TurnNavigation::Reveal, cx);
            }))
            .test_support()
            .into_any_element()
    }

    pub(super) fn turn_navigator(
        &mut self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let turns = turns(&self.rows);
        if turns.is_empty() {
            return None;
        }
        let current = self.turn_at_top(&turns).unwrap_or(0);
        let selected = self
            .navigator
            .selection
            .and_then(|key| turns.iter().position(|turn| turn.key == key))
            .unwrap_or(current);
        let focus = self.navigator.focus.is_focused(window);
        if focus && self.navigator.selected_index != Some(selected) {
            // Older pages can prepend marks while the focused turn keeps its identity.
            self.navigator
                .scroll
                .scroll_to_item(selected, gpui::ScrollStrategy::Nearest);
            self.navigator.selected_index = Some(selected);
        }
        let focused_key = focus
            .then(|| turns.get(selected).map(|turn| turn.key))
            .flatten();
        let preview_key = if focus && window.last_input_was_keyboard() {
            focused_key
        } else {
            self.navigator
                .hover
                .filter(|hover| turns.iter().any(|turn| turn.key == *hover))
                .or(focused_key)
        };
        let label = format!(
            "Loaded turns: selected {} of {}, current viewport turn {}. Use arrow keys and Enter to navigate.",
            selected + 1,
            turns.len(),
            current + 1
        );
        let rail = self.turn_rail(&turns, label, preview_key, cx);
        let preview = preview_key
            .and_then(|key| turns.iter().enumerate().find(|(_, turn)| turn.key == key))
            .map(|(index, turn)| self.turn_preview(index, turn, cx));
        Some(
            div()
                .absolute()
                .left(px(RAIL_INSET))
                .top(px(spacing::MD))
                .bottom(px(spacing::MD))
                .w(px(RAIL_HIT_WIDTH))
                .child(rail)
                .children(preview)
                .into_any_element(),
        )
    }
}
