//! The tiled team view: the project's seat chats side by side, one shared composer below.
//!
//! The lead fills the first column; the other seats stack two per column in roster order. Only
//! columns in or next to the viewport hold a transcript, so a large roster loads chats as they
//! scroll into view; a transcript the reader scrolled away from stays loaded to keep their place.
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

gpui::actions!(
    team_tiles,
    [SelectTile, FocusLeft, FocusRight, FocusUp, FocusDown]
);

pub(crate) fn team_tile_bindings() -> [KeyBinding; 6] {
    [
        KeyBinding::new("enter", SelectTile, Some("TeamTile")),
        KeyBinding::new("space", SelectTile, Some("TeamTile")),
        KeyBinding::new("left", FocusLeft, Some("TeamTile")),
        KeyBinding::new("right", FocusRight, Some("TeamTile")),
        KeyBinding::new("up", FocusUp, Some("TeamTile")),
        KeyBinding::new("down", FocusDown, Some("TeamTile")),
    ]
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
    column: usize,
    start: Rc<Cell<Pixels>>,
}

impl Render for TileResize {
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

    fn column_count(&self) -> usize {
        usize::from(self.lead.is_some()) + self.seats.len().div_ceil(2)
    }

    /// The seats in `column`, top first.
    fn column(&self, column: usize) -> &[RuntimeSeatView] {
        let column = match (&self.lead, column) {
            (Some(lead), 0) => return std::slice::from_ref(lead),
            (Some(_), column) => column - 1,
            (None, column) => column,
        };
        let start = column * 2;
        let end = (start + 2).min(self.seats.len());
        self.seats.get(start..end).unwrap_or_default()
    }

    fn position(&self, seat: SeatId) -> Option<(usize, usize)> {
        (0..self.column_count()).find_map(|column| {
            self.column(column)
                .iter()
                .position(|item| item.seat == seat)
                .map(|row| (column, row))
        })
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
        let wanted: Vec<RuntimeSeatView> = keep
            .clone()
            .flat_map(|column| self.column(column).to_vec())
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
        let Some((column, _)) = self.position(seat) else {
            return true;
        };
        let viewport = f32::from(self.scroll.bounds().size.width);
        if viewport <= 0. {
            return false;
        }
        let tile_width = self.tile_width();
        let left = column as f32 * tile_width;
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
        let Some((column, row)) = self.position(focused) else {
            return;
        };
        let Some(column) = column.checked_add_signed(step.0) else {
            return;
        };
        let rows = self.column(column).len();
        let Some(row) = row.checked_add_signed(step.1).filter(|_| rows > 0) else {
            return;
        };
        let Some(seat) = self
            .column(column)
            .get(row.min(rows - 1))
            .map(|seat| seat.seat)
        else {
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

    fn resize(&mut self, column: usize, width: f32, cx: &mut Context<Self>) {
        let width = width.clamp(MIN_TILE_WIDTH, crate::components::CHAT_COLUMN_MAX_WIDTH);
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
        div()
            .id(gpui::ElementId::Name(format!("team-tile-{id}").into()))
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
            .when(selected, |tile| {
                tile.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(theme.accent),
                )
            })
            .when(keyboard_focused && !selected, |tile| {
                tile.child(crate::theme::focus_outline(0., 2., theme.focus))
            })
    }

    fn render_divider(
        &self,
        column: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let focus = self
            .column(column)
            .first()
            .and_then(|seat| self.tiles.get(&seat.seat))?
            .divider_focus
            .clone();
        let press_focus = focus.clone();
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
            .top_0()
            // The resting line is the column's last pixel, where the tile header's border ends.
            .left(px((column + 1) as f32 * self.tile_width()
                - FILE_DIVIDER_HIT_WIDTH / 2.
                - 1.))
            .on_action(cx.listener(move |tiles, _: &ResizeLeft, _, cx| {
                tiles.resize(column, tiles.tile_width() - spacing::SM, cx);
            }))
            .on_action(cx.listener(move |tiles, _: &ResizeRight, _, cx| {
                tiles.resize(column, tiles.tile_width() + spacing::SM, cx);
            })),
        )
    }
}

impl Render for TeamTiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.visible_columns(window);
        let rendered = visible.start.saturating_sub(1)..(visible.end + 1).min(self.column_count());
        let missing = rendered
            .clone()
            .flat_map(|column| self.column(column).iter())
            .any(|seat| !self.tiles.contains_key(&seat.seat));
        let wanted: Vec<RuntimeSeatView> = rendered
            .clone()
            .flat_map(|column| self.column(column).to_vec())
            .collect();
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
        let columns: Vec<_> = rendered
            .clone()
            .map(|column| {
                let tiles: Vec<_> = self
                    .column(column)
                    .to_vec()
                    .iter()
                    .map(|seat| self.render_tile(seat, window, cx).into_any_element())
                    .collect();
                let rows = tiles.len();
                div()
                    .id(("team-column", column))
                    .flex_none()
                    .w(px(width))
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(tiles.into_iter().enumerate().map(|(row, tile)| {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .when(row + 1 < rows, |tile| {
                                tile.border_b_1().border_color(theme.border)
                            })
                            .child(tile)
                    }))
                    // A lone seat in the last column keeps the half-height tile of the others.
                    .when(rows == 1 && (self.lead.is_none() || column > 0), |column| {
                        column.child(div().flex_1())
                    })
            })
            .collect();
        // Dividers paint after every column, so the next column's chat never covers them.
        let dividers: Vec<_> = rendered
            .clone()
            .filter_map(|column| {
                let divider = self.render_divider(column, window, cx)?;
                Some(
                    div()
                        .id(("team-divider", column))
                        .absolute()
                        .inset_0()
                        .child(divider),
                )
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
                    let (column, start) = (drag.column, drag.start.clone());
                    let position = event.event.position.x;
                    let delta = f32::from(position - start.replace(position));
                    tiles.resize(column, tiles.tile_width() + delta, cx);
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
                    .flex()
                    .child(div().flex_none().w(px(width * rendered.start as f32)))
                    .children(columns)
                    .children(dividers),
            )
    }
}
