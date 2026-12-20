//! The tiled team view: the project's seat chats side by side, one shared composer below.
//!
//! The grid has two rows and as many columns as the tiles need. The lead starts as a full column
//! and the other seats as one cell each, placed in roster order into the first free spot; a tile
//! the user stretches over more cells pushes the ones after it along. Only columns in or next to
//! the viewport hold a transcript, so a large roster loads chats as they scroll into view; a
//! transcript the reader scrolled away from stays loaded to keep their place.
//!
//! Until the user ⌘-scrolls over the grid, the columns share its width equally, never narrower
//! than `MIN_TILE_WIDTH`; narrower grids scroll sideways.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc};

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, KeyBinding, Pixels, Render, ScrollHandle, Task,
    Window, div, point, prelude::*, px,
};
use hull_core::{ProjectId, SeatId, SeatView as RuntimeSeatView};

use super::SeatViewTarget;
use crate::runtime_data::RuntimeHostData;
use crate::theme::ActiveHullTheme as _;
use crate::theme::{BODY_SIZE, INLINE_ICON_SIZE, META_SIZE, spacing};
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
/// Scroll distance that moves the shared column width by one column.
const WHEEL_STEP: f32 = 48.0;
const WIDTH_EPSILON: f32 = 0.01;

fn tile_handles_working_directory_change(
    tile_project: ProjectId,
    shared: Option<SeatId>,
    project: ProjectId,
    seat: SeatId,
) -> bool {
    tile_project == project && shared != Some(seat)
}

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
        ShortenTile,
        WidenGrid,
        NarrowGrid
    ]
);

pub(crate) fn team_tile_bindings() -> [KeyBinding; 12] {
    [
        KeyBinding::new("shift-right", WidenTile, Some("TeamTile")),
        KeyBinding::new("shift-left", NarrowTile, Some("TeamTile")),
        KeyBinding::new("shift-down", TallenTile, Some("TeamTile")),
        KeyBinding::new("shift-up", ShortenTile, Some("TeamTile")),
        KeyBinding::new("alt-shift-right", WidenGrid, Some("TeamTile")),
        KeyBinding::new("alt-shift-left", NarrowGrid, Some("TeamTile")),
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

/// A seat's tile and where the grid puts it; `index` is the seat's place in `TeamTiles::seats`.
#[derive(Clone, Copy)]
struct Placed {
    index: usize,
    seat: SeatId,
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

/// The exit has finished drawing; the shell drops the grid and shows the single chat.
pub(crate) struct TilesLeft;

impl EventEmitter<TilesLeft> for TeamTiles {}

struct Tile {
    transcript: Entity<TranscriptView>,
    focus: FocusHandle,
    following: Option<hull_core::RunId>,
    run_task: Option<Task<()>>,
    queued: Vec<crate::runtime_data::QueuedMessage>,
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
    lead: Option<SeatId>,
    /// Every seat in grid order: the lead, then the others in roster order.
    seats: Vec<RuntimeSeatView>,
    /// Where the grid puts each seat, rebuilt whenever the roster or a span changes.
    layout: Vec<Placed>,
    column_count: usize,
    selected: SeatId,
    /// The grid is closing: the selected tile grows back to the full chat area and the others
    /// fade out, then `TilesLeft` is emitted. Toggling again reverses from the current frame.
    leaving: bool,
    /// The panel progress as last drawn, 0 (one chat) to 1 (tiled); the replying-to row follows it.
    progress: f32,
    /// The selected seat's own chat view, shared with the single presentation so its scroll
    /// position and history carry across the glide instead of a second transcript.
    shared: Option<SeatId>,
    /// Drawn once, so the entrance starts from the full chat area instead of adopting its end.
    drawn: bool,
    /// Bring the selected tile into view once the grid has been measured.
    reveal_pending: bool,
    /// Move keyboard focus after scrolling has mounted an offscreen tile.
    focus_pending: Option<SeatId>,
    /// The width the user ⌘-scrolled the columns to; `None` fits the columns to the grid.
    manual_width: Option<f32>,
    /// The width being drawn while it eases to `manual_width`, with the pointer x and the grid
    /// column under it that stay still meanwhile.
    shown_width: Option<f32>,
    pinned: Option<(f32, f32)>,
    /// ⌘-scroll distance not yet worth a whole column.
    wheel: f32,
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
                    Ok(RuntimeChange::SeatWorkingDirectory { project, seat }) => {
                        let updated = this.update(cx, |tiles, cx| {
                            tiles.invalidate_live_image_context(project, seat, cx);
                        });
                        if updated.is_err() {
                            break;
                        }
                        continue;
                    }
                    Ok(RuntimeChange::Run(change) | RuntimeChange::Transcript(change)) => {
                        Some(change)
                    }
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                let updated = this.update(cx, |tiles, cx| match change {
                    Some(change) if change.project == Some(tiles.project) => {
                        tiles.refresh_tile(change.owner, Some(change.run), cx);
                    }
                    Some(_) => {}
                    None => {
                        for seat in tiles.tiles.keys().copied().collect::<Vec<_>>() {
                            tiles.refresh_tile(seat, None, cx);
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
            layout: Vec::new(),
            column_count: 0,
            selected,
            leaving: false,
            progress: 0.,
            shared: None,
            drawn: false,
            reveal_pending: true,
            focus_pending: None,
            manual_width: None,
            shown_width: None,
            pinned: None,
            wheel: 0.,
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
        let lead = lead.filter(|lead| roster.iter().any(|seat| seat.seat == *lead));
        self.lead = lead;
        self.seats = roster
            .iter()
            .filter(|seat| Some(seat.seat) == lead)
            .chain(roster.iter().filter(|seat| Some(seat.seat) != lead))
            .cloned()
            .collect();
        let known = |seat: &SeatId| roster.iter().any(|item| item.seat == *seat);
        self.tiles.retain(|seat, _| known(seat));
        self.spans.retain(|seat, _| known(seat));
        self.relayout();
        self.focus_pending = self.focus_pending.filter(known);
        if self.selected != selected {
            self.selected = selected;
            self.reveal_pending = !self.reveal(selected);
        }
        cx.notify();
    }

    pub(crate) fn progress(&self) -> f32 {
        self.progress
    }

    pub(crate) fn transcript(&self, seat: SeatId) -> Option<Entity<TranscriptView>> {
        self.tiles.get(&seat).map(|tile| tile.transcript.clone())
    }

    /// Only the source of live updates changes when the recipient changes.
    pub(crate) fn share_transcript(
        &mut self,
        seat: SeatId,
        transcript: Entity<TranscriptView>,
        cx: &mut Context<Self>,
    ) {
        if self.shared == Some(seat)
            && self
                .tiles
                .get(&seat)
                .is_some_and(|tile| tile.transcript == transcript)
        {
            return;
        }
        if let Some(previous) = self
            .shared
            .replace(seat)
            .filter(|previous| *previous != seat)
        {
            self.follow_run(previous, cx);
        }
        transcript.update(cx, |transcript, cx| {
            transcript.set_turn_navigator_hidden(true);
            transcript.set_active(true, cx);
        });
        if let Some(tile) = self
            .tiles
            .get_mut(&seat)
            .filter(|tile| tile.transcript == transcript)
        {
            tile.run_task = None;
            tile.following = None;
        } else {
            // Transcript entities redraw themselves. Propagating every streamed token to the grid
            // redraws each visible, history-heavy neighbour and makes the active tile lag.
            self.tiles.insert(
                seat,
                Tile {
                    transcript,
                    focus: cx.focus_handle().tab_stop(true),
                    following: None,
                    run_task: None,
                    queued: self.queued(seat),
                },
            );
        }
        cx.notify();
    }

    pub(crate) fn is_leaving(&self) -> bool {
        self.leaving
    }

    pub(crate) fn set_leaving(&mut self, leaving: bool, cx: &mut Context<Self>) {
        self.leaving = leaving;
        cx.notify();
    }

    /// Every column's width: the dragged width, else an equal share of the grid.
    fn tile_width(&self) -> f32 {
        self.shown_width.or(self.manual_width).unwrap_or_else(|| {
            (f32::from(self.scroll.bounds().size.width) / self.column_count.max(1) as f32)
                .clamp(MIN_TILE_WIDTH, crate::components::CHAT_COLUMN_MAX_WIDTH)
        })
    }

    /// A transcript stays loaded while far from the viewport if its reader scrolled away from the
    /// latest message; one at the latest message reloads there.
    fn keeps(&self, seat: SeatId, wanted: &[Placed], cx: &gpui::App) -> bool {
        self.shared == Some(seat)
            || wanted.iter().any(|item| item.seat == seat)
            || self
                .tiles
                .get(&seat)
                .is_some_and(|tile| tile.transcript.read(cx).is_reading_history())
    }

    fn default_span(&self, seat: SeatId) -> Span {
        if self.lead == Some(seat) {
            Span::COLUMN
        } else {
            Span::CELL
        }
    }

    /// Places every tile once; call after the roster or a span changes.
    fn relayout(&mut self) {
        let spans: Vec<Span> = self
            .seats
            .iter()
            .map(|seat| {
                self.spans
                    .get(&seat.seat)
                    .copied()
                    .unwrap_or_else(|| self.default_span(seat.seat))
            })
            .collect();
        self.layout = place(&spans)
            .into_iter()
            .zip(self.seats.iter().zip(spans))
            .enumerate()
            .map(|(index, ((column, row), (seat, span)))| Placed {
                index,
                seat: seat.seat,
                column,
                row,
                span,
            })
            .collect();
        self.column_count = self.layout.iter().map(Placed::end).max().unwrap_or(0);
    }

    fn position(&self, seat: SeatId) -> Option<Placed> {
        self.layout
            .iter()
            .find(|placed| placed.seat == seat)
            .copied()
    }

    /// The tiles that touch any of `columns`.
    fn tiles_in(&self, columns: &Range<usize>) -> Vec<Placed> {
        self.layout
            .iter()
            .filter(|placed| placed.column < columns.end && placed.end() > columns.start)
            .copied()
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
        first.min(self.column_count)..last.min(self.column_count)
    }

    /// Loads the transcripts of the columns in and next to the viewport and drops the rest.
    fn mount(&mut self, visible: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let keep = visible.start.saturating_sub(1)..(visible.end + 1).min(self.column_count);
        let wanted = self.tiles_in(&keep);
        let kept: Vec<SeatId> = self
            .tiles
            .keys()
            .copied()
            .filter(|seat| self.keeps(*seat, &wanted, cx))
            .collect();
        self.tiles.retain(|seat, _| kept.contains(seat));
        for placed in wanted {
            let seat = self.seats[placed.index].clone();
            if self.tiles.contains_key(&seat.seat) || self.shared == Some(seat.seat) {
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
                transcript.set_turn_navigator_hidden(true);
                transcript
            });
            self.tiles.insert(
                seat.seat,
                Tile {
                    transcript,
                    focus: cx.focus_handle().tab_stop(true),
                    following: None,
                    run_task: None,
                    queued: self.queued(seat.seat),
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

    fn refresh_tile(
        &mut self,
        seat: SeatId,
        changed: Option<hull_core::RunId>,
        cx: &mut Context<Self>,
    ) {
        let queued = self.queued(seat);
        if let Some(tile) = self.tiles.get_mut(&seat) {
            tile.queued = queued;
            cx.notify();
        }
        // The shared chat is refreshed and fed by its seat view.
        let Some(tile) = self.tiles.get(&seat).filter(|_| self.shared != Some(seat)) else {
            return;
        };
        tile.transcript.update(cx, |transcript, cx| match changed {
            Some(run) => transcript.refresh_changed_run(run, cx),
            None => transcript.refresh_from_durable_event(cx),
        });
        self.follow_run(seat, cx);
    }

    /// Only the mounted, non-shared tile for the changed seat resolves its live Markdown paths
    /// against that seat's working directory. The selected seat's shared transcript is handled by
    /// its owning `SeatView`.
    fn invalidate_live_image_context(
        &mut self,
        project: ProjectId,
        seat: SeatId,
        cx: &mut Context<Self>,
    ) {
        if !tile_handles_working_directory_change(self.project, self.shared, project, seat) {
            return;
        }
        if let Some(tile) = self.tiles.get(&seat) {
            tile.transcript.update(cx, |transcript, cx| {
                transcript.invalidate_live_image_context(cx)
            });
        }
    }

    /// What Runtime holds for `seat`; a failed read is the chat's to report.
    fn queued(&self, seat: SeatId) -> Vec<crate::runtime_data::QueuedMessage> {
        let target = SeatViewTarget {
            project: Some(self.project),
            seat,
        };
        self.data.queued_seat_messages(target).unwrap_or_default()
    }

    /// Streams the seat's running turn into its tile, as the single seat chat does.
    fn follow_run(&mut self, seat: SeatId, cx: &mut Context<Self>) {
        if self.shared == Some(seat) {
            return;
        }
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
            self.layout
                .iter()
                .find(|placed| placed.covers(column, row))
                .map(|placed| placed.seat)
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
        if span == self.default_span(seat) {
            self.spans.remove(&seat);
        } else {
            self.spans.insert(seat, span);
        }
        self.relayout();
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

    /// Shows one more (`more`) or one fewer column across the grid.
    fn step_columns(&mut self, more: bool, anchor: f32, cx: &mut Context<Self>) {
        let view = f32::from(self.scroll.bounds().size.width);
        if view <= 0. {
            return;
        }
        let drawn = self.tile_width();
        let current = self.manual_width.unwrap_or(drawn);
        let shown = view / current;
        let nearest = shown.round();
        let shown = if (shown - nearest).abs() < WIDTH_EPSILON {
            nearest
        } else {
            shown
        };
        let target = if more {
            shown.floor() + 1.
        } else {
            (shown.ceil() - 1.).max(1.)
        };
        let width = (view / target).clamp(MIN_TILE_WIDTH, crate::components::CHAT_COLUMN_MAX_WIDTH);
        if (more && width >= current - WIDTH_EPSILON) || (!more && width <= current + WIDTH_EPSILON)
        {
            return;
        }
        // Keep the grid point under the pointer still as the columns change width.
        let anchored = (anchor - f32::from(self.scroll.offset().x)) / drawn;
        self.shown_width = Some(drawn);
        self.manual_width = Some(width);
        self.pinned = Some((anchor, anchored));
        cx.notify();
    }

    /// ⌘-scroll over the grid widens (scrolling up) or narrows all columns together; true when
    /// the event is the grid's, so the chat under the pointer must not scroll with it.
    fn wheel(&mut self, event: &gpui::ScrollEvent, cx: &mut Context<Self>) -> bool {
        let delta = f32::from(event.delta.pixel_delta(px(spacing::LG)).y);
        if !event.modifiers.platform
            || delta == 0.
            || !self.scroll.bounds().contains(&event.position)
        {
            self.wheel = 0.;
            return false;
        }
        self.wheel += delta;
        if self.wheel.abs() >= WHEEL_STEP {
            let anchor = f32::from(event.position.x - self.scroll.bounds().left());
            self.step_columns(self.wheel < 0., anchor, cx);
            self.wheel = 0.;
        }
        true
    }

    fn render_tile(
        &self,
        seat: &RuntimeSeatView,
        header: f32,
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
            AppSeatStatus::Failed | AppSeatStatus::ModelUnavailable => {
                (status.label(), theme.status_error)
            }
            AppSeatStatus::Idle | AppSeatStatus::Unknown => (status.label(), theme.text_muted),
        };
        let tile = self.tiles.get(&id);
        let keyboard_focused = tile
            .is_some_and(|tile| tile.focus.is_focused(window) && window.last_input_was_keyboard());
        let selected = id == self.selected;
        let name = seat.display_name.clone();
        let span = self.position(id).map_or(Span::CELL, |placed| placed.span);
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
            .on_any_mouse_down(cx.listener(move |tiles, _, _, cx| tiles.select(id, cx)))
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
            .on_action(cx.listener(|tiles, _: &WidenGrid, _, cx| tiles.step_columns(false, 0., cx)))
            .on_action(cx.listener(|tiles, _: &NarrowGrid, _, cx| tiles.step_columns(true, 0., cx)))
            .child(
                div()
                    .h(px(TILE_HEADER_HEIGHT * header))
                    .opacity(header)
                    .overflow_hidden()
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
                    // Cached, so a working tile's redraws leave its neighbours' drawings alone.
                    .children(tile.map(|tile| {
                        tile.transcript
                            .clone()
                            .cached(gpui::StyleRefinement::default().w_full().flex_1().min_h_0())
                    }))
                    .children(
                        tile.and_then(|tile| super::queued::tile_queue(id, &tile.queued, cx)),
                    ),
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
                // A resize starts on a hover-only child. Let it claim the press before the tile
                // selects itself, so dragging another tile keeps the current recipient.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
}

impl Render for TeamTiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.visible_columns(window);
        let rendered = visible.start.saturating_sub(1)..(visible.end + 1).min(self.column_count);
        let placed = self.tiles_in(&rendered);
        let wanted = &placed;
        let missing = wanted
            .iter()
            .any(|seat| !self.tiles.contains_key(&seat.seat));
        let stale = self.tiles.keys().any(|seat| !self.keeps(*seat, wanted, cx));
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
        if let (Some(target), Some(shown)) = (self.manual_width, self.shown_width) {
            // Ease the columns to their new width, a fixed share of the gap per frame, keeping
            // the grid point under the pointer still.
            let next = if cx.reduce_motion() || (target - shown).abs() < 0.5 {
                target
            } else {
                shown + (target - shown) * 0.25
            };
            self.shown_width = (next != target).then_some(next);
            if let Some((anchor, column)) = self.pinned {
                let count = self.column_count as f32;
                let view = f32::from(self.scroll.bounds().size.width);
                let min = (view - next * count).min(0.);
                self.scroll
                    .set_offset(point(px((anchor - column * next).clamp(min, 0.)), px(0.)));
            }
            if self.shown_width.is_some() {
                window.request_animation_frame();
            } else {
                self.pinned = None;
            }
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
        // The selected tile glides between the full chat area and its cell while the others fade
        // in behind it, nearest first with a little spread, and out again in reverse when leaving.
        // The progress settles at 0 or 1, so scrolling or streaming never replays it.
        let target = !self.leaving && self.drawn;
        if !self.drawn {
            self.drawn = true;
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let entry = if cx.reduce_motion() {
            f32::from(u8::from(target))
        } else {
            crate::interaction_motion::panel_progress("team-tiles-enter", target, window, cx)
        };
        self.progress = entry;
        if self.leaving && entry <= 0. {
            cx.defer_in(window, |tiles, _, cx| {
                if tiles.leaving {
                    cx.emit(TilesLeft);
                }
            });
        }
        let selected_column = self
            .position(self.selected)
            .map_or(0, |placed| placed.column);
        let grid_width = Some(self.scroll.bounds().size.width)
            .filter(|width| *width > px(0.))
            .unwrap_or(window.viewport_size().width);
        let grid_left = px(f32::from(-self.scroll.offset().x).max(0.));
        // A cell's left and width, and its top and height as fractions of the grid. The selected
        // cell blends from the whole viewport to its tile.
        let cell = |placed: &Placed| {
            let (left, w) = (
                px(placed.column as f32 * width),
                px(placed.span.columns as f32 * width),
            );
            let (top, h) = (placed.row as f32 / rows, placed.span.rows as f32 / rows);
            if placed.seat == self.selected {
                (
                    grid_left + (left - grid_left) * entry,
                    top * entry,
                    grid_width + (w - grid_width) * entry,
                    1. + (h - 1.) * entry,
                )
            } else {
                (left, top, w, h)
            }
        };
        let seats = &self.seats;
        // The selected tile paints last, over the others.
        let ordered = placed
            .iter()
            .filter(|placed| placed.seat != self.selected)
            .chain(placed.iter().filter(|placed| placed.seat == self.selected));
        let tiles: Vec<_> = ordered
            .map(|placed| {
                // The selected tile's header folds away as it fills the chat area, which has none.
                let header = if placed.seat == self.selected {
                    entry
                } else {
                    1.
                };
                let tile = self.render_tile(&seats[placed.index], header, window, cx);
                let opacity = if placed.seat == self.selected {
                    1.
                } else {
                    let near = placed.column.abs_diff(selected_column).min(4) as f32 / 4.;
                    let spread = (placed.seat.to_string().bytes()).fold(0_u32, |sum, byte| {
                        sum.wrapping_mul(31).wrapping_add(byte.into())
                    }) % 100;
                    let delay = 0.45 * near + 0.15 * (spread as f32 / 100.);
                    ((entry - delay) / (1. - delay)).clamp(0., 1.)
                };
                let (left, top, w, h) = cell(placed);
                // The selected tile's seams fade in as it leaves the full chat area, which has none.
                let seam = theme.border.opacity(header);
                let mut cell = div()
                    .opacity(opacity)
                    .id(gpui::ElementId::Name(
                        format!("team-cell-{}", placed.seat).into(),
                    ))
                    .absolute()
                    .left(left)
                    .top(gpui::relative(top))
                    .w(w)
                    .h(gpui::relative(h))
                    .flex()
                    .child(tile);
                // Draw each internal edge once, even if the next cell is empty.
                if placed.end() < self.column_count {
                    cell = cell.child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .h_full()
                            .w(px(1.))
                            .bg(seam),
                    );
                }
                if placed.row + placed.span.rows < GRID_ROWS {
                    cell = cell.child(
                        div()
                            .absolute()
                            .left_0()
                            .bottom_0()
                            .w_full()
                            .h(px(1.))
                            .bg(seam),
                    );
                }
                cell
            })
            .collect();
        // The selection ring paints last and spans the whole cell, so the lines at a tile's edges
        // never cut into the ring.
        let ring: Vec<_> = placed
            .iter()
            .filter(|placed| placed.seat == self.selected)
            .map(|placed| {
                let (left, top, w, h) = cell(placed);
                div()
                    .absolute()
                    .left(left)
                    .top(gpui::relative(top))
                    .w(w)
                    .h(gpui::relative(h))
                    .border_2()
                    .border_color(theme.accent.opacity(entry))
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
                    .w(px(width * self.column_count as f32))
                    .children(tiles)
                    .children(ring),
            )
            // ⌘-scroll is claimed before the chat under the pointer can scroll with it.
            .child({
                let tiles = cx.entity();
                gpui::canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let tiles = tiles.clone();
                        window.on_mouse_event(move |event: &gpui::ScrollEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture
                                && tiles.update(cx, |tiles, cx| tiles.wheel(event, cx))
                            {
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .size_full()
            })
    }
}

#[cfg(test)]
mod tests;
