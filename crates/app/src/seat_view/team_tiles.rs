//! The tiled team view: the project's seat chats side by side, one shared composer below.
//!
//! The grid has two rows and as many columns as the tiles need. The lead starts as a full column
//! and the other seats as one cell each, placed in roster order into the first free spot; a tile
//! the user stretches over more cells pushes the ones after it along. Only columns in or next to
//! the viewport hold a transcript, so a large roster loads chats as they scroll into view; a
//! transcript the reader scrolled away from stays loaded to keep their place.
//!
//! Until the user drags a divider, the columns share the grid's width equally, never narrower
//! than `MIN_TILE_WIDTH`; narrower grids scroll sideways.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc};

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, KeyBinding, Pixels, Render, ScrollHandle, Task,
    Window, div, point, prelude::*, px,
};
use hull_core::{ProjectId, SeatId, SeatView as RuntimeSeatView};

use super::SeatViewTarget;
use super::file_preview::{ResizeLeft, ResizeRight, resize_divider};
use crate::runtime_data::RuntimeHostData;
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, FILE_DIVIDER_HIT_WIDTH, INLINE_ICON_SIZE, META_SIZE, spacing};
use crate::transcript::TranscriptView;
use crate::view_model::{AppSeatStatus, app_seat_status_for_view};

const MIN_TILE_WIDTH: f32 = 360.0;
const TILE_HEADER_HEIGHT: f32 = 36.0;
const GRID_ROWS: usize = 2;
const MAX_TILE_COLUMNS: usize = 4;
/// The pointer target of a tile's edge grips; the visible grip is smaller.
const GRIP_HIT: f32 = 14.0;
const GRIP_LENGTH: f32 = 28.0;
const GRIP_THICKNESS: f32 = 3.0;

gpui::actions!(
    team_tiles,
    [
        SelectTile,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        WidenTile,
        NarrowTile,
        TallenTile,
        ShortenTile
    ]
);

pub(crate) fn team_tile_bindings() -> [KeyBinding; 10] {
    [
        KeyBinding::new("shift-right", WidenTile, Some("TeamTile")),
        KeyBinding::new("shift-left", NarrowTile, Some("TeamTile")),
        KeyBinding::new("shift-down", TallenTile, Some("TeamTile")),
        KeyBinding::new("shift-up", ShortenTile, Some("TeamTile")),
        KeyBinding::new("enter", SelectTile, Some("TeamTile")),
        KeyBinding::new("space", SelectTile, Some("TeamTile")),
        KeyBinding::new("left", FocusLeft, Some("TeamTile")),
        KeyBinding::new("right", FocusRight, Some("TeamTile")),
        KeyBinding::new("up", FocusUp, Some("TeamTile")),
        KeyBinding::new("down", FocusDown, Some("TeamTile")),
    ]
}

/// How many grid cells a tile covers: columns wide, rows tall.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Span {
    columns: usize,
    rows: usize,
}

impl Span {
    const CELL: Self = Self {
        columns: 1,
        rows: 1,
    };
    const COLUMN: Self = Self {
        columns: 1,
        rows: GRID_ROWS,
    };

    fn clamped(columns: usize, rows: usize) -> Self {
        Self {
            columns: columns.clamp(1, MAX_TILE_COLUMNS),
            rows: rows.clamp(1, GRID_ROWS),
        }
    }
}

/// Where each span lands, in order: the first free spot scanning down a column and then right.
/// Growing a tile moves the ones after it; shrinking lets them move back.
fn place(spans: &[Span]) -> Vec<(usize, usize)> {
    let mut taken: Vec<[bool; GRID_ROWS]> = Vec::new();
    spans
        .iter()
        .map(|span| {
            let mut column = 0;
            loop {
                taken.resize(taken.len().max(column + span.columns), [false; GRID_ROWS]);
                let fits = |row: usize| {
                    (column..column + span.columns)
                        .all(|c| (row..row + span.rows).all(|r| !taken[c][r]))
                };
                if let Some(row) = (0..=GRID_ROWS - span.rows).find(|row| fits(*row)) {
                    for cells in &mut taken[column..column + span.columns] {
                        cells[row..row + span.rows].fill(true);
                    }
                    return (column, row);
                }
                column += 1;
            }
        })
        .collect()
}

/// A seat's tile and where the grid puts it.
#[derive(Clone)]
struct Placed {
    seat: RuntimeSeatView,
    column: usize,
    row: usize,
    span: Span,
}

impl Placed {
    fn end(&self) -> usize {
        self.column + self.span.columns
    }

    fn covers(&self, column: usize, row: usize) -> bool {
        (self.column..self.end()).contains(&column)
            && (self.row..self.row + self.span.rows).contains(&row)
    }
}

/// The shell opens the chosen seat, so the header, plan and composer follow it.
pub(crate) struct SelectSeat(pub(crate) SeatId);

impl EventEmitter<SelectSeat> for TeamTiles {}

struct Tile {
    transcript: Entity<TranscriptView>,
    focus: FocusHandle,
    /// The resize divider on this column's right edge; only a column's first tile uses it.
    divider_focus: FocusHandle,
    following: Option<hull_core::RunId>,
    run_task: Option<Task<()>>,
}

#[derive(Clone)]
struct TileResize {
    /// The tile's first column and how many it spans: its right edge follows the pointer.
    column: usize,
    columns: usize,
    start: Rc<Cell<Pixels>>,
}

impl Render for TileResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A drag on a tile's grip: which edges it moves and where the tile started, so the span
/// snaps to the cell under the pointer.
#[derive(Clone)]
struct SpanResize {
    seat: SeatId,
    base: Span,
    columns: bool,
    rows: bool,
    origin: Rc<Cell<gpui::Point<Pixels>>>,
}

impl Render for SpanResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(crate) struct TeamTiles {
    data: RuntimeHostData,
    project: ProjectId,
    lead: Option<RuntimeSeatView>,
    /// Every other seat, in roster order.
    seats: Vec<RuntimeSeatView>,
    selected: SeatId,
    /// Bring the selected tile into view once the grid has been measured.
    reveal_pending: bool,
    /// Move keyboard focus after scrolling has mounted an offscreen tile.
    focus_pending: Option<SeatId>,
    /// The width the user dragged the columns to; `None` fits the columns to the grid.
    manual_width: Option<f32>,
    /// The tiles the user resized; every other seat has its default span.
    spans: HashMap<SeatId, Span>,
    scroll: ScrollHandle,
    tiles: HashMap<SeatId, Tile>,
    _run_changes: Task<()>,
}

impl TeamTiles {
    pub(crate) fn new(
        data: RuntimeHostData,
        project: ProjectId,
        selected: SeatId,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut changes = data.subscribe_changes();
        let run_changes = cx.spawn(async move |this, cx| {
            use hull_runtime::RuntimeChange;
            use tokio::sync::broadcast::error::RecvError;
            loop {
                let change = match changes.recv().await {
                    Ok(RuntimeChange::Run(change)) => Some(change),
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                let updated = this.update(cx, |tiles, cx| match change {
                    Some(change) if change.project == Some(tiles.project) => {
                        tiles.refresh_tile(change.owner, cx);
                    }
                    Some(_) => {}
                    None => {
                        for seat in tiles.tiles.keys().copied().collect::<Vec<_>>() {
                            tiles.refresh_tile(seat, cx);
                        }
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        Self {
            data,
            project,
            lead: None,
            seats: Vec::new(),
            selected,
            reveal_pending: true,
            focus_pending: None,
            manual_width: None,
            spans: HashMap::new(),
            scroll: ScrollHandle::new(),
            tiles: HashMap::new(),
            _run_changes: run_changes,
        }
    }

    /// Shows `roster` (one project's seats in roster order) with `selected` as the recipient.
    pub(crate) fn set_roster(
        &mut self,
        data: RuntimeHostData,
        roster: &[RuntimeSeatView],
        lead: Option<SeatId>,
        selected: SeatId,
        cx: &mut Context<Self>,
    ) {
        let project = roster.first().map_or(self.project, |seat| seat.project);
        if project != self.project || !self.data.same_host(&data) {
            self.tiles.clear();
            self.spans.clear();
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.data = data;
        self.project = project;
        self.lead = lead.and_then(|lead| roster.iter().find(|seat| seat.seat == lead).cloned());
        self.seats = roster
            .iter()
            .filter(|seat| Some(seat.seat) != lead)
            .cloned()
            .collect();
        let known = |seat: &SeatId| roster.iter().any(|item| item.seat == *seat);
        self.tiles.retain(|seat, _| known(seat));
        self.spans.retain(|seat, _| known(seat));
        self.focus_pending = self.focus_pending.filter(known);
        if self.selected != selected {
            self.selected = selected;
            self.reveal_pending = !self.reveal(selected);
        }
        cx.notify();
    }

    /// Every column's width: the dragged width, else an equal share of the grid.
    fn tile_width(&self) -> f32 {
        self.manual_width.unwrap_or_else(|| {
            (f32::from(self.scroll.bounds().size.width) / self.column_count().max(1) as f32)
                .clamp(MIN_TILE_WIDTH, crate::components::CHAT_COLUMN_MAX_WIDTH)
        })
    }

    /// A transcript stays loaded while far from the viewport if its reader scrolled away from the
    /// latest message; one at the latest message reloads there.
    fn keeps(&self, seat: SeatId, wanted: &[RuntimeSeatView], cx: &gpui::App) -> bool {
        wanted.iter().any(|item| item.seat == seat)
            || self
                .tiles
                .get(&seat)
                .is_some_and(|tile| tile.transcript.read(cx).is_reading_history())
    }

    fn span(&self, seat: &RuntimeSeatView) -> Span {
        self.spans.get(&seat.seat).copied().unwrap_or_else(|| {
            if Some(seat.seat) == self.lead.as_ref().map(|lead| lead.seat) {
                Span::COLUMN
            } else {
                Span::CELL
            }
        })
    }

    /// Every tile with its place: the lead first, then the other seats in roster order.
    fn layout(&self) -> Vec<Placed> {
        let seats: Vec<&RuntimeSeatView> = self.lead.iter().chain(&self.seats).collect();
        let spans: Vec<Span> = seats.iter().map(|seat| self.span(seat)).collect();
        place(&spans)
            .into_iter()
            .zip(seats.into_iter().zip(spans))
            .map(|((column, row), (seat, span))| Placed {
                seat: seat.clone(),
                column,
                row,
                span,
            })
            .collect()
    }

    fn column_count(&self) -> usize {
        self.layout().iter().map(Placed::end).max().unwrap_or(0)
    }

    fn position(&self, seat: SeatId) -> Option<Placed> {
        self.layout()
            .into_iter()
            .find(|placed| placed.seat.seat == seat)
    }

    /// The tiles that touch any of `columns`.
    fn tiles_in(&self, columns: &Range<usize>) -> Vec<Placed> {
        self.layout()
            .into_iter()
            .filter(|placed| placed.column < columns.end && placed.end() > columns.start)
            .collect()
    }

    /// Columns the viewport shows, from the last painted scroll position.
    fn visible_columns(&self, window: &Window) -> Range<usize> {
        let width = Some(self.scroll.bounds().size.width)
            .filter(|width| *width > px(0.))
            .unwrap_or(window.viewport_size().width);
        let left = f32::from(-self.scroll.offset().x).max(0.);
        let tile_width = self.tile_width();
        let first = (left / tile_width).floor() as usize;
        let last = ((left + f32::from(width)) / tile_width).ceil() as usize;
        first.min(self.column_count())..last.min(self.column_count())
    }

    /// Loads the transcripts of the columns in and next to the viewport and drops the rest.
    fn mount(&mut self, visible: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let keep = visible.start.saturating_sub(1)..(visible.end + 1).min(self.column_count());
        let wanted: Vec<RuntimeSeatView> = self
            .tiles_in(&keep)
            .into_iter()
            .map(|placed| placed.seat)
            .collect();
        let kept: Vec<SeatId> = self
            .tiles
            .keys()
            .copied()
            .filter(|seat| self.keeps(*seat, &wanted, cx))
            .collect();
        self.tiles.retain(|seat, _| kept.contains(seat));
        for seat in wanted {
            if self.tiles.contains_key(&seat.seat) {
                continue;
            }
            let target = SeatViewTarget {
                project: Some(seat.project),
                seat: seat.seat,
            };
            let data = self.data.clone();
            let transcript = cx.new(|cx| {
                let mut transcript = TranscriptView::new(
                    data,
                    target,
                    seat.display_name.clone(),
                    Some(&seat),
                    window,
                    cx,
                );
                transcript.hide_turn_navigator();
                transcript
            });
            cx.observe(&transcript, |_, _, cx| cx.notify()).detach();
            self.tiles.insert(
                seat.seat,
                Tile {
                    transcript,
                    focus: cx.focus_handle().tab_stop(true),
                    divider_focus: cx.focus_handle().tab_stop(true),
                    following: None,
                    run_task: None,
                },
            );
            self.follow_run(seat.seat, cx);
        }
        if let Some(seat) = self
            .focus_pending
            .filter(|seat| self.tiles.contains_key(seat))
        {
            self.focus_pending = None;
            self.tiles[&seat].focus.focus(window, cx);
        }
        cx.notify();
    }

    fn refresh_tile(&mut self, seat: SeatId, cx: &mut Context<Self>) {
        let Some(tile) = self.tiles.get(&seat) else {
            return;
        };
        tile.transcript.update(cx, |transcript, cx| {
            transcript.refresh_from_durable_event(cx)
        });
        self.follow_run(seat, cx);
    }

    /// Streams the seat's running turn into its tile, as the single seat chat does.
    fn follow_run(&mut self, seat: SeatId, cx: &mut Context<Self>) {
        let target = SeatViewTarget {
            project: Some(self.project),
            seat,
        };
        let data = self.data.clone();
        let task = cx.spawn(async move |this, cx| {
            let Ok(Some(admitted)) = data.seat_run_state(target).await else {
                return;
            };
            // The tiles may have closed while the run was read.
            this.update(cx, |tiles, cx| {
                let Some(tile) = tiles.tiles.get_mut(&seat) else {
                    return;
                };
                if tile.following == Some(admitted.run) {
                    return;
                }
                match tiles.data.observe_admitted_run(admitted) {
                    Ok(started) => {
                        tile.following = Some(admitted.run);
                        tile.transcript.update(cx, |transcript, cx| {
                            transcript.attach_started_run(started, cx);
                        });
                    }
                    Err(error) => tracing::warn!(%error, "could not observe a team tile's run"),
                }
            })
            .ok();
        });
        if let Some(tile) = self.tiles.get_mut(&seat) {
            tile.run_task = Some(task);
        }
    }

    /// Scrolls the grid so `seat`'s column is fully in view; false before the grid is measured.
    fn reveal(&mut self, seat: SeatId) -> bool {
        let Some(placed) = self.position(seat) else {
            return true;
        };
        let viewport = f32::from(self.scroll.bounds().size.width);
        if viewport <= 0. {
            return false;
        }
        let tile_width = self.tile_width() * placed.span.columns as f32;
        let left = placed.column as f32 * self.tile_width();
        let mut scroll = f32::from(-self.scroll.offset().x);
        if left < scroll {
            scroll = left;
        } else if left + tile_width > scroll + viewport {
            scroll = left + tile_width - viewport;
        }
        self.scroll.set_offset(point(px(-scroll), px(0.)));
        true
    }

    fn move_focus(&mut self, step: (isize, isize), window: &mut Window, cx: &mut Context<Self>) {
        let Some(focused) = self
            .tiles
            .iter()
            .find(|(_, tile)| tile.focus.is_focused(window))
            .map(|(seat, _)| *seat)
        else {
            return;
        };
        let Some(from) = self.position(focused) else {
            return;
        };
        // The cell just past the focused tile's edge in the direction moved.
        let target = match step {
            (1, _) => Some((from.end(), from.row)),
            (-1, _) => from.column.checked_sub(1).map(|column| (column, from.row)),
            (_, 1) => Some((from.column, from.row + from.span.rows)),
            _ => from.row.checked_sub(1).map(|row| (from.column, row)),
        };
        let Some(seat) = target.and_then(|(column, row)| {
            self.layout()
                .into_iter()
                .find(|placed| placed.covers(column, row))
                .map(|placed| placed.seat.seat)
        }) else {
            return;
        };
        self.reveal(seat);
        if let Some(tile) = self.tiles.get(&seat) {
            self.focus_pending = None;
            tile.focus.focus(window, cx);
        } else {
            self.focus_pending = Some(seat);
        }
        cx.notify();
    }

    /// A tile the user picked is already in view, so the grid stays put while the recipient moves.
    fn select(&mut self, seat: SeatId, cx: &mut Context<Self>) {
        self.selected = seat;
        cx.emit(SelectSeat(seat));
    }

    /// Changes `seat`'s span; the default span is not stored.
    fn set_span(&mut self, seat: SeatId, span: Span, cx: &mut Context<Self>) {
        let default = self
            .lead
            .as_ref()
            .filter(|lead| lead.seat == seat)
            .map_or(Span::CELL, |_| Span::COLUMN);
        if span == default {
            self.spans.remove(&seat);
        } else {
            self.spans.insert(seat, span);
        }
        cx.notify();
    }

    /// Grows or shrinks the tile by whole cells; keyboard users reach the grips' drags here.
    fn step_span(&mut self, seat: SeatId, columns: isize, rows: isize, cx: &mut Context<Self>) {
        let Some(placed) = self.position(seat) else {
            return;
        };
        let span = Span::clamped(
            placed.span.columns.saturating_add_signed(columns),
            placed.span.rows.saturating_add_signed(rows),
        );
        self.set_span(seat, span, cx);
        self.reveal(seat);
    }

    fn resize(&mut self, column: usize, width: f32, cx: &mut Context<Self>) {
        let view = f32::from(self.scroll.bounds().size.width);
        let width = if view > 0. {
            // Snap to a whole number of columns across the grid, so no tile is ever cut off by
            // the window's edge at rest.
            let most = (view / MIN_TILE_WIDTH).floor().max(1.);
            let fewest = (view / crate::components::CHAT_COLUMN_MAX_WIDTH)
                .ceil()
                .clamp(1., most);
            (view / (view / width).round().clamp(fewest, most))
                .clamp(MIN_TILE_WIDTH, crate::components::CHAT_COLUMN_MAX_WIDTH)
        } else {
            width.clamp(MIN_TILE_WIDTH, crate::components::CHAT_COLUMN_MAX_WIDTH)
        };
        // Keep the dragged column's left edge still, so the divider follows the pointer.
        let left = column as f32 * self.tile_width() + f32::from(self.scroll.offset().x);
        self.manual_width = Some(width);
        self.scroll
            .set_offset(point(px(left - column as f32 * width), px(0.)));
        cx.notify();
    }

    fn render_tile(
        &self,
        seat: &RuntimeSeatView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.hull_theme();
        let id = seat.seat;
        let (path, tone) = crate::seat_symbol::seat_icon(seat.seat, seat.icon.as_deref());
        let status = app_seat_status_for_view(seat);
        let (label, color) = match status {
            AppSeatStatus::Running => ("Working", theme.status_running),
            AppSeatStatus::Waiting | AppSeatStatus::Stale => (status.label(), theme.status_waiting),
            AppSeatStatus::Failed => (status.label(), theme.status_error),
            AppSeatStatus::Idle | AppSeatStatus::Unknown => (status.label(), theme.text_muted),
        };
        let tile = self.tiles.get(&id);
        let keyboard_focused = tile
            .is_some_and(|tile| tile.focus.is_focused(window) && window.last_input_was_keyboard());
        let selected = id == self.selected;
        let name = seat.display_name.clone();
        let span = self.span(seat);
        div()
            .id(gpui::ElementId::Name(format!("team-tile-{id}").into()))
            .group(format!("team-tile-{id}"))
            .debug_selector(move || format!("team-tile-{id}"))
            // Only the tile itself, not a control inside its chat, takes the tile keys.
            .when(
                tile.is_some_and(|tile| tile.focus.is_focused(window)),
                |tile| tile.key_context("TeamTile"),
            )
            .when_some(tile, |element, tile| element.track_focus(&tile.focus))
            .role(gpui::Role::Group)
            .aria_label(if selected {
                format!("{name}, replying")
            } else {
                name.clone()
            })
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |tiles, _, _, cx| tiles.select(id, cx)))
            .on_action(cx.listener(move |tiles, _: &SelectTile, _, cx| tiles.select(id, cx)))
            .on_action(
                cx.listener(move |tiles, _: &WidenTile, _, cx| tiles.step_span(id, 1, 0, cx)),
            )
            .on_action(
                cx.listener(move |tiles, _: &NarrowTile, _, cx| tiles.step_span(id, -1, 0, cx)),
            )
            .on_action(
                cx.listener(move |tiles, _: &TallenTile, _, cx| tiles.step_span(id, 0, 1, cx)),
            )
            .on_action(
                cx.listener(move |tiles, _: &ShortenTile, _, cx| tiles.step_span(id, 0, -1, cx)),
            )
            .child(
                div()
                    .h(px(TILE_HEADER_HEIGHT))
                    .flex_none()
                    .px(px(spacing::MD))
                    .flex()
                    .items_center()
                    .gap(px(spacing::ICON_GAP))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        gpui::svg()
                            .path(path)
                            .flex_none()
                            .size(px(INLINE_ICON_SIZE))
                            .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(META_SIZE))
                            .text_color(color)
                            .child(label),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(tile.map(|tile| tile.transcript.clone())),
            )
            .when(keyboard_focused && !selected, |tile| {
                tile.child(crate::theme::focus_outline(0., 2., theme.focus))
            })
            .children(self.grips(id, span, cx))
    }

    /// The tile's edge grips, shown while the pointer is over it or a drag is under way: right
    /// edge, bottom edge and the corner for both. Dragging snaps the tile to whole cells.
    fn grips(&self, seat: SeatId, span: Span, cx: &mut Context<Self>) -> [gpui::AnyElement; 3] {
        let theme = cx.hull_theme();
        let group = format!("team-tile-{seat}");
        let grip = |name: &'static str, columns: bool, rows: bool| {
            let origin: Rc<Cell<gpui::Point<Pixels>>> = Rc::default();
            let area = div()
                .id(gpui::ElementId::Name(format!("{name}-{seat}").into()))
                .absolute()
                .role(gpui::Role::Splitter)
                .aria_label(match (columns, rows) {
                    (true, false) => "Resize tile width",
                    (false, true) => "Resize tile height",
                    _ => "Resize tile",
                })
                .flex()
                .items_center()
                .justify_center()
                .on_drag(
                    SpanResize {
                        seat,
                        base: span,
                        columns,
                        rows,
                        origin: origin.clone(),
                    },
                    move |drag, _, window, cx| {
                        drag.origin.set(window.mouse_position());
                        cx.new(|_| drag.clone())
                    },
                );
            let mark = div()
                .rounded_full()
                .bg(theme.border_strong)
                .invisible()
                .group_hover(group.clone(), |style| style.visible());
            (area, mark)
        };
        let (right, right_mark) = grip("team-tile-grip-right", true, false);
        let (bottom, bottom_mark) = grip("team-tile-grip-bottom", false, true);
        let (corner, corner_mark) = grip("team-tile-grip-corner", true, true);
        [
            right
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(GRIP_HIT))
                .cursor_ew_resize()
                .child(right_mark.w(px(GRIP_THICKNESS)).h(px(GRIP_LENGTH)))
                .into_any_element(),
            bottom
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(GRIP_HIT))
                .cursor_ns_resize()
                .child(bottom_mark.h(px(GRIP_THICKNESS)).w(px(GRIP_LENGTH)))
                .into_any_element(),
            corner
                .right_0()
                .bottom_0()
                .size(px(GRIP_HIT))
                .cursor_nwse_resize()
                .child(corner_mark.size(px(GRIP_THICKNESS * 2.)))
                .into_any_element(),
        ]
    }

    /// The resize divider on `placed`'s right edge, as tall as the tile.
    fn render_divider(
        &self,
        placed: &Placed,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let focus = self.tiles.get(&placed.seat.seat)?.divider_focus.clone();
        let press_focus = focus.clone();
        let (column, columns) = (placed.column, placed.span.columns);
        let rows = placed.span.rows as f32 / GRID_ROWS as f32;
        Some(
            resize_divider(
                "team-tile-divider",
                "Resize team chats",
                gpui::Axis::Horizontal,
                &focus,
                window,
                cx,
                move |handle| {
                    handle
                        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                            press_focus.focus(window, cx);
                        })
                        .on_drag(
                            TileResize {
                                column,
                                columns,
                                start: Rc::default(),
                            },
                            |drag, offset, window, cx| {
                                drag.start.set(window.mouse_position().x - offset.x);
                                cx.new(|_| drag.clone())
                            },
                        )
                },
            )
            .key_context("FileDivider")
            .absolute()
            .top(gpui::relative(placed.row as f32 / GRID_ROWS as f32))
            .h(gpui::relative(rows))
            // The resting line is the tile's last pixel, where the tile header's border ends.
            .left(px(placed.end() as f32 * self.tile_width()
                - FILE_DIVIDER_HIT_WIDTH / 2.
                - 1.))
            .on_action(cx.listener(move |tiles, _: &ResizeLeft, _, cx| {
                tiles.resize(
                    column,
                    tiles.tile_width() - spacing::SM / columns as f32,
                    cx,
                );
            }))
            .on_action(cx.listener(move |tiles, _: &ResizeRight, _, cx| {
                tiles.resize(
                    column,
                    tiles.tile_width() + spacing::SM / columns as f32,
                    cx,
                );
            })),
        )
    }
}

impl Render for TeamTiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.visible_columns(window);
        let rendered = visible.start.saturating_sub(1)..(visible.end + 1).min(self.column_count());
        let placed = self.tiles_in(&rendered);
        let wanted: Vec<RuntimeSeatView> =
            placed.iter().map(|placed| placed.seat.clone()).collect();
        let missing = wanted
            .iter()
            .any(|seat| !self.tiles.contains_key(&seat.seat));
        let stale = self
            .tiles
            .keys()
            .any(|seat| !self.keeps(*seat, &wanted, cx));
        if missing || stale {
            cx.defer_in(window, move |tiles, window, cx| {
                tiles.mount(visible, window, cx)
            });
        }
        if self.reveal_pending {
            cx.on_next_frame(window, |tiles, _, cx| {
                if tiles.reveal_pending && tiles.reveal(tiles.selected) {
                    tiles.reveal_pending = false;
                    cx.notify();
                }
            });
        }
        let width = self.tile_width();
        if self.manual_width.is_none() {
            // The grid is measured as it paints, so a resized window fits the columns a frame later.
            let measured = self.scroll.bounds().size.width;
            cx.on_next_frame(window, move |tiles, _, cx| {
                if tiles.scroll.bounds().size.width != measured {
                    cx.notify();
                }
            });
        }
        let theme = cx.hull_theme();
        let rows = GRID_ROWS as f32;
        // The other tiles fade in behind the selected one, nearest first with a little spread.
        // The progress settles at 1, so scrolling or streaming never replays it.
        let entry = if cx.reduce_motion() {
            1.
        } else {
            crate::interaction_motion::panel_progress("team-tiles-enter", true, window, cx)
        };
        let selected_column = self
            .position(self.selected)
            .map_or(0, |placed| placed.column);
        let tiles: Vec<_> = placed
            .iter()
            .map(|placed| {
                let tile = self.render_tile(&placed.seat, window, cx);
                let opacity = if placed.seat.seat == self.selected {
                    1.
                } else {
                    let near = placed.column.abs_diff(selected_column).min(4) as f32 / 4.;
                    let spread = (placed.seat.seat.to_string().bytes()).fold(0_u32, |sum, byte| {
                        sum.wrapping_mul(31).wrapping_add(byte.into())
                    }) % 100;
                    let delay = 0.45 * near + 0.15 * (spread as f32 / 100.);
                    ((entry - delay) / (1. - delay)).clamp(0., 1.)
                };
                div()
                    .opacity(opacity)
                    .id(gpui::ElementId::Name(
                        format!("team-cell-{}", placed.seat.seat).into(),
                    ))
                    .absolute()
                    .left(px(placed.column as f32 * width))
                    .top(gpui::relative(placed.row as f32 / rows))
                    .w(px(placed.span.columns as f32 * width))
                    .h(gpui::relative(placed.span.rows as f32 / rows))
                    .flex()
                    // The tile above another, or above an empty cell, ends in a line.
                    .when(placed.row + placed.span.rows < GRID_ROWS, |cell| {
                        cell.border_b_1().border_color(theme.border)
                    })
                    .child(tile)
            })
            .collect();
        // Dividers paint after every tile, so the next tile's chat never covers them.
        let dividers: Vec<_> = placed
            .iter()
            .filter_map(|placed| {
                let divider = self.render_divider(placed, window, cx)?;
                Some(
                    div()
                        .id(gpui::ElementId::Name(
                            format!("team-divider-{}", placed.seat.seat).into(),
                        ))
                        .absolute()
                        .inset_0()
                        .child(divider),
                )
            })
            .collect();
        // The selection ring paints last and spans the whole cell, so neither the divider on the
        // tile's right edge nor the line under it cuts into the ring.
        let ring: Vec<_> = placed
            .iter()
            .filter(|placed| placed.seat.seat == self.selected)
            .map(|placed| {
                div()
                    .absolute()
                    .left(px(placed.column as f32 * width))
                    .top(gpui::relative(placed.row as f32 / rows))
                    .w(px(placed.span.columns as f32 * width))
                    .h(gpui::relative(placed.span.rows as f32 / rows))
                    .border_2()
                    .border_color(theme.accent)
            })
            .collect();
        div()
            .id("team-tiles")
            .debug_selector(|| "team-tiles".into())
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .on_drag_move(
                cx.listener(|tiles, event: &gpui::DragMoveEvent<TileResize>, _, cx| {
                    let drag = event.drag(cx);
                    let (columns, start) = (drag.columns, drag.start.clone());
                    let column = drag.column;
                    let position = event.event.position.x;
                    let delta = f32::from(position - start.replace(position));
                    tiles.resize(column, tiles.tile_width() + delta / columns as f32, cx);
                }),
            )
            .on_drag_move(
                cx.listener(|tiles, event: &gpui::DragMoveEvent<SpanResize>, _, cx| {
                    let drag = event.drag(cx).clone();
                    let moved = event.event.position - drag.origin.get();
                    let columns = if drag.columns {
                        let cells = f32::from(moved.x) / tiles.tile_width();
                        (drag.base.columns as f32 + cells).round().max(1.) as usize
                    } else {
                        drag.base.columns
                    };
                    let rows = if drag.rows {
                        let cell = f32::from(tiles.scroll.bounds().size.height) / GRID_ROWS as f32;
                        (drag.base.rows as f32 + f32::from(moved.y) / cell)
                            .round()
                            .max(1.) as usize
                    } else {
                        drag.base.rows
                    };
                    tiles.set_span(drag.seat, Span::clamped(columns, rows), cx);
                }),
            )
            .on_action(cx.listener(|tiles, _: &FocusLeft, window, cx| {
                tiles.move_focus((-1, 0), window, cx);
            }))
            .on_action(cx.listener(|tiles, _: &FocusRight, window, cx| {
                tiles.move_focus((1, 0), window, cx);
            }))
            .on_action(cx.listener(|tiles, _: &FocusUp, window, cx| {
                tiles.move_focus((0, -1), window, cx);
            }))
            .on_action(cx.listener(|tiles, _: &FocusDown, window, cx| {
                tiles.move_focus((0, 1), window, cx);
            }))
            .child(
                div()
                    .relative()
                    .h_full()
                    .w(px(width * self.column_count() as f32))
                    .children(tiles)
                    .children(dividers)
                    .children(ring),
            )
    }
}

#[cfg(test)]
mod tests;
