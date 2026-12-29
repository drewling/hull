use gpui::AnimationExt as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, prelude::*, px,
};
use gpui_component::ActiveTheme as _;
use gpui_kit::TestSupportExt;

use super::{
    ContentBlock, Role, TaskId, TranscriptMessageKey, TranscriptRow, TranscriptView, presentation,
};
use crate::theme::{ActiveHullTheme as _, LABEL_SIZE, META_SIZE, spacing};

/// From the pane's left and top edges to the first mark.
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
const REST_OPACITY: f32 = 0.25;
/// Mark width and opacity by distance, in turns, from the hovered position.
const HOVER_WIDTHS: [f32; 6] = [RAIL_WIDTH, 15.95, 11.0, 7.0, 5.5, spacing::XXS];
const HOVER_OPACITIES: [f32; 6] = [1.0, 0.89, 0.625, 0.36, REST_OPACITY, REST_OPACITY];

/// Reads `table` at a fractional distance so marks glide while the hovered position moves.
fn at_distance(table: &[f32; 6], distance: f32) -> f32 {
    let last = table.len() - 1;
    let below = (distance.floor() as usize).min(last);
    let above = (below + 1).min(last);
    table[below] + (table[above] - table[below]) * distance.fract()
}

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

pub(super) struct Turn {
    key: TranscriptMessageKey,
    row: usize,
    prompt: String,
    reply: Option<String>,
}

pub(super) fn turns(rows: &[TranscriptRow]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let Some(message) = row.message() else {
            continue;
        };
        if !matches!(message.role(), Role::User | Role::Assistant)
            || message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolCall(_)))
        {
            continue;
        }
        let Some((_, text)) = presentation::transcript_display_message(message) else {
            continue;
        };
        let text = crate::format::without_control_and_bidi(&crate::components::plain_text(&text));
        if text.trim().is_empty() {
            continue;
        }
        match message.role() {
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
    /// The last previewed turn, so the marks ease back from where the pointer left.
    anchor: usize,
    /// Whether a preview was open last frame; each opening starts its position spring afresh.
    preview_open: bool,
    preview_opening: u32,
    /// A team tile is too narrow to give the rail its gutter, so it reads without one.
    pub(super) hidden: bool,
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
            anchor: 0,
            preview_open: false,
            preview_opening: 0,
            hidden: false,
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
        let turns = &self.navigation_turns;
        self.turn_at_top(turns)
            .and_then(|index| turns.get(index))
            .map(|turn| turn.key)
    }

    /// Scrolls to the prompt a handoff created, now or when the page holding it loads.
    pub(crate) fn reveal_prompt(&mut self, task: TaskId, cx: &mut Context<Self>) {
        self.pending_reveal = Some(task);
        self.reveal_pending_prompt(cx);
    }

    pub(super) fn reveal_pending_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.pending_reveal else {
            return;
        };
        let Some(index) = self.rows.iter().position(|row| {
            matches!(row.key(), TranscriptMessageKey::Prompt { task: prompt, .. } if prompt == task)
        }) else {
            self.load_next_reveal_page(cx);
            return;
        };
        self.pending_reveal = None;
        self.list.pause_following_tail();
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.reveal_item(self, index, cx);
        cx.notify();
    }

    fn jump_to_turn(&mut self, key: TranscriptMessageKey, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.rows.iter().position(|row| {
            row.key() == key
                && row
                    .message()
                    .is_some_and(|message| message.role() == Role::User)
        }) else {
            return false;
        };
        let scroll_motion = self.scroll_motion.clone();
        scroll_motion.reveal_item(self, index, cx);
        self.navigator.selection = Some(key);
        cx.notify();
        true
    }

    fn navigate_turn(&mut self, navigation: TurnNavigation, cx: &mut Context<Self>) {
        let turns = &self.navigation_turns;
        if turns.is_empty() {
            return;
        }
        let current = self
            .navigator
            .selection
            .and_then(|selected| turns.iter().position(|turn| turn.key == selected))
            .unwrap_or_else(|| self.turn_at_top(turns).unwrap_or(0));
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
        (position, amount): (f32, f32),
        cx: &mut Context<Self>,
    ) -> gpui::UniformList {
        let theme = cx.hull_theme();
        let keys = turns.iter().map(|turn| turn.key).collect::<Vec<_>>();
        let weak = cx.entity().downgrade();
        gpui::uniform_list("turn-navigator-marks", keys.len(), move |range, _, _| {
            range
                .filter_map(|index| {
                    keys.get(index)
                        .copied()
                        .map(|key| Self::turn_mark(index, key, (position, amount), &weak, theme))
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
        (position, amount): (f32, f32),
        owner: &gpui::WeakEntity<Self>,
        theme: crate::theme::Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let hover_owner = owner.clone();
        let click_owner = owner.clone();
        let distance = (position - index as f32).abs();
        let width = MARK_WIDTH + (at_distance(&HOVER_WIDTHS, distance) - MARK_WIDTH) * amount;
        let opacity =
            REST_OPACITY + (at_distance(&HOVER_OPACITIES, distance) - REST_OPACITY) * amount;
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
            .child({
                let bar = div()
                    .w(px(width))
                    .h(px(MARK_HEIGHT))
                    .bg(theme.text.opacity(opacity));
                #[cfg(test)]
                let bar = bar.debug_selector(move || format!("turn-mark-bar-{index}"));
                bar
            })
    }

    fn turn_preview(&self, position: f32, turn: &Turn, cx: &gpui::App) -> impl IntoElement {
        let theme = cx.hull_theme();
        let scroll = self.navigator.scroll.0.borrow().base_handle.clone();
        let available_height = self.list.viewport_bounds().size.height
            - px(self.turn_rail_top(cx) + spacing::MD + PREVIEW_HEIGHT);
        let preview_top = (px(MARK_PITCH * position) + scroll.offset().y)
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
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .line_height(px(PREVIEW_PROMPT_LINE))
                            .child(turn.prompt.clone()),
                    )
                    .when_some(turn.reply.clone(), |lines, reply| {
                        lines.child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(px(LABEL_SIZE))
                                .line_height(px(PREVIEW_REPLY_LINE))
                                .text_color(theme.text_muted)
                                .child(reply),
                        )
                    })
                    // The text fades in per turn; the card itself keeps its surface.
                    .with_animation(
                        gpui::ElementId::Name(
                            format!("turn-preview-text-{}", turn.key.suffix()).into(),
                        ),
                        gpui::Animation::new(cx.theme().motion_tokens().duration_fast),
                        |lines, progress| lines.opacity(0.4 + 0.6 * progress),
                    ),
            )
            .test_support()
    }

    fn turn_rail(
        &self,
        turns: &[Turn],
        label: String,
        motion: (f32, f32),
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let marks = self.turn_marks(turns, motion, cx);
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

    /// The rail starts [`RAIL_INSET`] below the pane's top, or below the title strip where the
    /// strip's window controls reach over it. A mark sits in the middle of its pitch.
    fn turn_rail_top(&self, cx: &gpui::App) -> f32 {
        let strip = if crate::shell::title_strip_controls(cx) > RAIL_INSET {
            self.title_strip_inset()
        } else {
            0.
        };
        strip + RAIL_INSET - (MARK_PITCH - MARK_HEIGHT) / 2.
    }

    /// Reads without the turn rail and its gutter, keeping the tile's text inset.
    pub(crate) fn set_turn_navigator_hidden(&mut self, hidden: bool) {
        self.navigator.hidden = hidden;
    }

    pub(super) fn turn_navigator(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let turns = &self.navigation_turns;
        if self.navigator.hidden || turns.is_empty() {
            return None;
        }
        let current = self.turn_at_top(turns).unwrap_or(0);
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
        let previewed =
            preview_key.and_then(|key| turns.iter().enumerate().find(|(_, turn)| turn.key == key));
        let navigator = &mut self.navigator;
        if let Some((index, _)) = previewed {
            navigator.anchor = index;
        }
        if previewed.is_some() && !navigator.preview_open {
            navigator.preview_opening = navigator.preview_opening.wrapping_add(1);
        }
        navigator.preview_open = previewed.is_some();
        // One spring carries the hovered position, so a sweep retargets to the turn under the
        // pointer instead of queuing the turns it crossed; Reduce Motion settles at once.
        let spring = cx.theme().motion_tokens().spring_control;
        let position = gpui_kit::base::motion::spring(
            format!("turn-navigator-position-{}", navigator.preview_opening),
            navigator.anchor as f32,
            spring,
            window,
            cx,
        );
        let amount = gpui_kit::base::motion::spring(
            "turn-navigator-amount",
            if previewed.is_some() { 1.0_f32 } else { 0.0 },
            spring,
            window,
            cx,
        );
        let rail = self.turn_rail(turns, label, (position, amount), cx);
        let preview = previewed.map(|(_, turn)| self.turn_preview(position, turn, cx));
        Some(
            div()
                .absolute()
                .left(px(RAIL_INSET))
                .top(px(self.turn_rail_top(cx)))
                .bottom(px(spacing::MD))
                .w(px(RAIL_HIT_WIDTH))
                .child(rail)
                .children(preview)
                .into_any_element(),
        )
    }
}
