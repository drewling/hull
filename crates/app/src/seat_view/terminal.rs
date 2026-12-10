//! Bottom terminal panel: a login shell in the seat's working folder.
//!
//! `alacritty_terminal` owns the PTY, the escape-sequence parser and the grid; this file turns
//! its grid into GPUI text and key presses into bytes. The app shell keeps each seat's
//! [`TerminalSession`] while Hull runs, so switching seats hides the panel and leaves the shell
//! running.

use std::{borrow::Cow, cell::Cell, path::PathBuf, rc::Rc, sync::Arc};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::Point,
    sync::FairMutex,
    term::{Config, TermMode, cell::Flags},
    tty,
    vte::ansi::{Color, CursorShape, NamedColor},
};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Hsla, InteractiveElement,
    IntoElement, KeyBinding, Keystroke, ParentElement, Pixels, Render, Rgba, SharedString,
    StatefulInteractiveElement, Styled, StyledText, TextRun, Window, div, prelude::*, px,
};
use gpui_component::{ActiveTheme as _, Icon, input::Paste};
use gpui_kit::assets::IconName;
use tokio::sync::mpsc;

use super::SeatView;
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, INLINE_ICON_SIZE, META_SIZE, Theme, spacing};

type Term = alacritty_terminal::Term<Events>;

const HEADER_HEIGHT: f32 = 36.0;
const LINE_HEIGHT: f32 = 20.0;
const CARET_HEIGHT: f32 = 15.0;
/// Whole panel, header included.
const DEFAULT_HEIGHT: f32 = 240.0;
const MIN_HEIGHT: f32 = 120.0;
const DIVIDER_HIT_HEIGHT: f32 = 8.0;
const SCROLLBACK_LINES: usize = 10_000;

gpui::actions!(hull_terminal, [ResizeUp, ResizeDown]);

/// ⌘V is bound here because the app binds Paste only for text inputs. Tab and Shift-Tab are
/// unbound so they reach the shell instead of moving focus.
pub(crate) fn terminal_bindings() -> [KeyBinding; 5] {
    [
        KeyBinding::new("tab", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("shift-tab", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("up", ResizeUp, Some("TerminalDivider")),
        KeyBinding::new("down", ResizeDown, Some("TerminalDivider")),
        KeyBinding::new("cmd-v", Paste, Some("Terminal")),
    ]
}

#[derive(Clone)]
struct TerminalResize(Rc<Cell<Pixels>>);

impl Render for TerminalResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Clone)]
struct Events(mpsc::UnboundedSender<Event>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        // The receiver is gone only when the session ended; there is nobody left to tell.
        self.0.send(event).ok();
    }
}

struct Size {
    columns: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// One seat's shell. Dropping the last handle ends the loop thread, which hangs up the shell.
pub(crate) struct TerminalSession {
    term: Arc<FairMutex<Term>>,
    input: EventLoopSender,
    folder: PathBuf,
    size: Cell<(usize, usize)>,
    /// The panel's height, kept so the seat's panel returns at the size it was left.
    height: Cell<f32>,
    /// Whether the terminal, not the composer, last had the seat's keyboard focus.
    focused: Cell<bool>,
    _events: gpui::Task<()>,
}

/// The shell exited by itself.
pub(crate) struct TerminalExited;

impl EventEmitter<TerminalExited> for TerminalSession {}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // A thread that is already gone has nothing left to stop.
        self.input.send(Msg::Shutdown).ok();
    }
}

impl TerminalSession {
    fn spawn(folder: PathBuf, cx: &mut App) -> std::io::Result<Entity<Self>> {
        let (events, mut received) = mpsc::unbounded_channel();
        let size = Size {
            columns: 80,
            lines: 24,
        };
        let window_size = WindowSize {
            num_lines: 24,
            num_cols: 80,
            cell_width: 1,
            cell_height: 1,
        };
        let pty = tty::new(
            &tty::Options {
                working_directory: Some(folder.clone()),
                ..tty::Options::default()
            },
            window_size,
            0,
        )?;
        let term = Arc::new(FairMutex::new(Term::new(
            Config {
                scrolling_history: SCROLLBACK_LINES,
                ..Config::default()
            },
            &size,
            Events(events.clone()),
        )));
        let event_loop = EventLoop::new(term.clone(), Events(events), pty, false, false)?;
        let input = event_loop.channel();
        event_loop.spawn();
        Ok(cx.new(|cx| {
            let reply = input.clone();
            let events = cx.spawn(async move |session, cx| {
                while let Some(event) = received.recv().await {
                    match event {
                        Event::Wakeup => session.update(cx, |_, cx| cx.notify()).ok(),
                        Event::PtyWrite(text) => {
                            reply.send(Msg::Input(Cow::Owned(text.into_bytes()))).ok();
                            Some(())
                        }
                        Event::Exit | Event::ChildExit(_) => {
                            session.update(cx, |_, cx| cx.emit(TerminalExited)).ok()
                        }
                        _ => Some(()),
                    };
                }
            });
            Self {
                term,
                input,
                folder,
                size: Cell::new((80, 24)),
                height: Cell::new(DEFAULT_HEIGHT),
                focused: Cell::new(false),
                _events: events,
            }
        }))
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.term.lock().scroll_display(Scroll::Bottom);
        // A closed channel means the shell already exited and the session is ending.
        self.input.send(Msg::Input(bytes.into())).ok();
    }

    fn paste(&self, text: &str) {
        let text = if self.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            // A pasted end marker would end the paste early and run the rest as typed input.
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        };
        self.write(text.into_bytes());
    }

    fn resize(&self, columns: usize, lines: usize) {
        if self.size.replace((columns, lines)) == (columns, lines) {
            return;
        }
        self.term.lock().resize(Size { columns, lines });
        self.input
            .send(Msg::Resize(WindowSize {
                num_lines: u16::try_from(lines).unwrap_or(u16::MAX),
                num_cols: u16::try_from(columns).unwrap_or(u16::MAX),
                cell_width: 1,
                cell_height: 1,
            }))
            .ok();
    }

    /// The visible grid as plain text, one line per row, for VoiceOver.
    pub(crate) fn text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        (0..grid.screen_lines())
            .map(|line| {
                let row = &grid[alacritty_terminal::index::Line(line as i32)];
                (0..grid.columns())
                    .map(|column| row[alacritty_terminal::index::Column(column)].c)
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A seat view's panel over its seat's session.
pub(super) struct TerminalPanel {
    pub(super) session: Entity<TerminalSession>,
    focus: FocusHandle,
    pub(super) resize_focus: FocusHandle,
    /// Focus the terminal when the panel is next drawn; a rebuilt view may not be drawn yet.
    refocus: bool,
    scroll_remainder: f32,
    _subscriptions: [gpui::Subscription; 4],
}

impl TerminalPanel {
    /// Focuses the terminal on its first draw when it last had the seat's focus.
    fn attach(
        session: Entity<TerminalSession>,
        composer: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<SeatView>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let (terminal, typing) = (session.clone(), session.clone());
        let subscriptions = [
            cx.on_focus(&focus, window, move |_, _, cx| {
                terminal.read(cx).focused.set(true);
            }),
            cx.on_focus_in(composer, window, move |_, _, cx| {
                typing.read(cx).focused.set(false);
            }),
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &session,
                window,
                |view, _, _: &TerminalExited, window, cx| {
                    view.close_terminal(window, cx);
                },
            ),
        ];
        let refocus = session.read(cx).focused.get();
        Self {
            session,
            focus,
            resize_focus: cx.focus_handle().tab_stop(true),
            refocus,
            scroll_remainder: 0.,
            _subscriptions: subscriptions,
        }
    }
}

impl TerminalPanel {
    /// Focus listeners fire only for drawn elements, so a focus made before the first draw is
    /// recorded here.
    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.session.read(cx).focused.set(true);
        self.focus.focus(window, cx);
    }
}

impl SeatView {
    pub(crate) fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.focus(window, cx);
            return;
        }
        let (Some(project), seat) = (self.target.project, self.target.seat) else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.terminal_task = Some(cx.spawn_in(window, async move |this, cx| {
            let folder = data.seat_working_directory(project, seat).await;
            this.update_in(cx, |this, window, cx| {
                if this.target != target || this.terminal.is_some() {
                    return;
                }
                let spawned = folder.and_then(|folder| {
                    TerminalSession::spawn(folder, cx).map_err(|e| e.to_string())
                });
                match spawned {
                    Ok(session) => {
                        let composer = this.editor.read(cx).focus_handle(cx);
                        let terminal =
                            TerminalPanel::attach(session.clone(), &composer, window, cx);
                        terminal.focus(window, cx);
                        this.terminal = Some(terminal);
                        cx.emit(super::SeatViewEvent::TerminalOpened(session));
                    }
                    Err(error) => {
                        this.composer_error =
                            Some(format!("Could not open Terminal: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Shows the seat's running session at its last height when its view is rebuilt, with focus
    /// back in the terminal if it had it.
    pub(crate) fn restore_terminal(
        &mut self,
        session: Entity<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal.is_none() {
            let composer = self.editor.read(cx).focus_handle(cx);
            self.terminal = Some(TerminalPanel::attach(session, &composer, window, cx));
            cx.notify();
        }
    }

    /// Ends the seat's session: the app shell drops its handle on `TerminalClosed`.
    pub(super) fn close_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.end_terminal(cx) {
            self.editor.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// Ends the seat's session without moving focus, for a project that was archived or deleted.
    pub(crate) fn end_terminal(&mut self, cx: &mut Context<Self>) -> bool {
        if self.terminal.take().is_none() {
            return false;
        }
        cx.emit(super::SeatViewEvent::TerminalClosed);
        cx.notify();
        true
    }

    fn terminal_max_height(window: &Window) -> f32 {
        (f32::from(window.viewport_size().height) * 0.7).max(MIN_HEIGHT)
    }

    fn resize_terminal_by(&mut self, delta: f32, window: &Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            let max = Self::terminal_max_height(window);
            let height = &terminal.session.read(cx).height;
            height.set((height.get().min(max) + delta).clamp(MIN_HEIGHT, max));
            cx.notify();
        }
    }

    pub(super) fn render_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let theme = cx.hull_theme();
        let font = gpui::font(cx.theme().mono_font_family.clone());
        let font_id = window.text_system().resolve_font(&font);
        let cell_width = window
            .text_system()
            .advance(font_id, px(BODY_SIZE), 'm')
            .map_or(px(8.), |size| size.width);
        let max_height = Self::terminal_max_height(window);
        let terminal = self.terminal.as_mut()?;
        if std::mem::take(&mut terminal.refocus) {
            terminal.focus(window, cx);
        }
        let focused = terminal.focus.contains_focused(window, cx);
        let session = terminal.session.read(cx);
        let text = session.text();
        let (rows, caret) = grid_rows(&session.term.lock(), &theme, &font, focused);
        let resize_panel = cx.entity();
        let home = std::env::home_dir();
        let folder = match home
            .as_deref()
            .and_then(|home| session.folder.strip_prefix(home).ok())
        {
            Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
            Some(rest) => format!("~/{}", rest.display()),
            None => session.folder.display().to_string(),
        };
        let focus = terminal.focus.clone();
        let height = session.height.get().min(max_height);
        Some(
            div()
                .id("terminal-panel")
                .debug_selector(|| "terminal-panel".into())
                .flex_none()
                .relative()
                .w_full()
                .h(px(height))
                .flex()
                .flex_col()
                .bg(theme.bg)
                .border_t_1()
                .border_color(theme.border)
                .on_drag_move(cx.listener(
                    |this, event: &gpui::DragMoveEvent<TerminalResize>, window, cx| {
                        let position = event.event.position.y;
                        let delta = f32::from(event.drag(cx).0.replace(position) - position);
                        this.resize_terminal_by(delta, window, cx);
                    },
                ))
                .child(self.terminal_divider(window, cx))
                .child(self.terminal_header(&folder, &theme, cx))
                .child(
                    div()
                        .id("terminal-grid")
                        .key_context("Terminal")
                        .track_focus(&focus)
                        .role(gpui::Role::Terminal)
                        .aria_label("Terminal")
                        .aria_value(text)
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .px(px(spacing::MD))
                        .py(px(spacing::SM))
                        .font(font)
                        .text_size(px(BODY_SIZE))
                        .line_height(px(LINE_HEIGHT))
                        .text_color(theme.text)
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            let Some(terminal) = &this.terminal else {
                                return;
                            };
                            let session = terminal.session.read(cx);
                            // Copy the mode out: `write` takes the same lock, which is not reentrant.
                            let mode = *session.term.lock().mode();
                            if let Some(bytes) = key_bytes(&event.keystroke, &mode) {
                                session.write(bytes);
                                cx.stop_propagation();
                            }
                        }))
                        .on_action(cx.listener(|this, _: &Paste, _, cx| {
                            if let Some(terminal) = &this.terminal
                                && let Some(text) =
                                    cx.read_from_clipboard().and_then(|item| item.text())
                            {
                                terminal.session.read(cx).paste(&text);
                            }
                        }))
                        .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, cx| {
                            if let Some(terminal) = &mut this.terminal {
                                let total = terminal.scroll_remainder
                                    + f32::from(event.delta.pixel_delta(px(LINE_HEIGHT)).y)
                                        / LINE_HEIGHT;
                                let lines = total.trunc();
                                terminal.scroll_remainder = total - lines;
                                terminal
                                    .session
                                    .read(cx)
                                    .term
                                    .lock()
                                    .scroll_display(Scroll::Delta(lines as i32));
                                cx.notify();
                            }
                        }))
                        .child(
                            gpui::canvas(
                                move |bounds, _, cx| {
                                    resize_panel.update(cx, |view, cx| {
                                        if let Some(terminal) = &view.terminal {
                                            let inner = bounds.size.width - px(2. * spacing::MD);
                                            let columns =
                                                (inner / cell_width).floor().max(2.) as usize;
                                            let lines = ((bounds.size.height
                                                - px(2. * spacing::SM))
                                                / px(LINE_HEIGHT))
                                            .floor()
                                            .max(1.)
                                                as usize;
                                            terminal.session.read(cx).resize(columns, lines);
                                        }
                                    });
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                        .children(caret.map(|point| {
                            let caret = div()
                                .absolute()
                                .left(px(spacing::MD) + cell_width * point.column.0 as f32)
                                .top(px(spacing::SM
                                    + point.line.0 as f32 * LINE_HEIGHT
                                    + (LINE_HEIGHT - CARET_HEIGHT) / 2.))
                                .w(cell_width)
                                .h(px(CARET_HEIGHT));
                            if focused {
                                caret.bg(theme.text)
                            } else {
                                caret.border_1().border_color(theme.text_faint)
                            }
                        }))
                        .children(rows),
                ),
        )
    }

    fn terminal_divider(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self
            .terminal
            .as_ref()
            .map(|terminal| terminal.resize_focus.clone());
        let focused = focus.as_ref();
        let ring = focused
            .is_some_and(|focus| focus.is_focused(window) && window.last_input_was_keyboard());
        let theme = cx.hull_theme();
        let mut divider = div()
            .id("resize-terminal")
            .key_context("TerminalDivider")
            .role(gpui::Role::Splitter)
            .aria_label("Resize terminal")
            .absolute()
            .top(px(-DIVIDER_HIT_HEIGHT / 2.))
            .left_0()
            .w_full()
            .h(px(DIVIDER_HIT_HEIGHT))
            .when(ring, |divider| {
                divider.child(crate::theme::focus_outline(3., 0., theme.focus))
            })
            .on_action(cx.listener(|this, _: &ResizeUp, window, cx| {
                this.resize_terminal_by(spacing::SM, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResizeDown, window, cx| {
                this.resize_terminal_by(-spacing::SM, window, cx);
            }))
            .child(
                gpui_component::resizable::resize_handle::<TerminalResize, TerminalResize>(
                    "resize-terminal-handle",
                    gpui::Axis::Vertical,
                )
                .on_drag(TerminalResize(Rc::default()), |drag, _, window, cx| {
                    drag.0.set(window.mouse_position().y);
                    cx.new(|_| drag.clone())
                }),
            );
        if let Some(focus) = focus {
            divider = divider.track_focus(&focus);
        }
        divider
    }

    fn terminal_header(&self, folder: &str, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .pl(px(spacing::MD))
            .pr(px(spacing::XS))
            .border_b_1()
            .border_color(theme.border)
            .child(
                Icon::new(IconName::Folder)
                    .size(px(INLINE_ICON_SIZE))
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(folder.to_owned())),
            )
            .child(
                crate::components::action_button(
                    "close-terminal",
                    crate::components::ActionVariant::Icon,
                    crate::components::ActionSize::Small,
                )
                .accessibility_label("Close terminal")
                .child(Icon::new(IconName::Close).size(px(INLINE_ICON_SIZE)))
                .tooltip("Close terminal")
                .on_click(cx.listener(|this, _, window, cx| this.close_terminal(window, cx))),
            )
    }
}

/// The rows to draw, and where the caret goes when the shell shows it on screen.
fn grid_rows(
    term: &Term,
    theme: &Theme,
    font: &gpui::Font,
    focused: bool,
) -> (Vec<gpui::Div>, Option<Point>) {
    let content = term.renderable_content();
    let columns = term.columns();
    let lines = term.screen_lines();
    let offset = content.display_offset as i32;
    let mut cells = vec![vec![None; columns]; lines];
    for cell in content.display_iter {
        let (Ok(row), column) = (
            usize::try_from(cell.point.line.0 + offset),
            cell.point.column.0,
        ) else {
            continue;
        };
        if let Some(slot) = cells.get_mut(row).and_then(|row| row.get_mut(column)) {
            *slot = Some(cell.cell.clone());
        }
    }
    let cursor = (content.display_offset == 0 && content.cursor.shape != CursorShape::Hidden)
        .then_some(content.cursor.point);
    let rows = cells
        .into_iter()
        .enumerate()
        .map(|(row, cells)| {
            let mut text = String::new();
            let mut runs: Vec<TextRun> = Vec::new();
            for (column, cell) in cells.into_iter().enumerate() {
                let Some(cell) = cell else { continue };
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let character = if cell.flags.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    cell.c
                };
                let under_caret = focused
                    && cursor.is_some_and(|point| {
                        point.line.0 == row as i32 && point.column.0 == column
                    });
                let run = text_run(&cell, character.len_utf8(), under_caret, theme, font);
                text.push(character);
                match runs.last_mut() {
                    Some(last) if same_style(last, &run) => last.len += run.len,
                    _ => runs.push(run),
                }
            }
            div()
                .h(px(LINE_HEIGHT))
                .flex_none()
                .whitespace_nowrap()
                .child(StyledText::new(text).with_runs(runs))
        })
        .collect();
    (rows, cursor)
}

fn same_style(a: &TextRun, b: &TextRun) -> bool {
    a.font == b.font
        && a.color == b.color
        && a.background_color == b.background_color
        && a.underline == b.underline
        && a.strikethrough == b.strikethrough
}

fn text_run(
    cell: &alacritty_terminal::term::cell::Cell,
    len: usize,
    under_caret: bool,
    theme: &Theme,
    font: &gpui::Font,
) -> TextRun {
    let mut foreground = color(cell.fg, theme);
    let mut background = color(cell.bg, theme);
    if cell.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut foreground, &mut background);
    }
    if cell.flags.contains(Flags::DIM) {
        foreground = foreground.opacity(0.6);
    }
    let background = (cell.bg != Color::Named(NamedColor::Background)
        || cell.flags.contains(Flags::INVERSE))
    .then_some(background);
    if under_caret {
        foreground = theme.bg;
    }
    let mut font = font.clone();
    if cell.flags.intersects(Flags::BOLD) {
        font.weight = gpui::FontWeight::BOLD;
    }
    if cell.flags.contains(Flags::ITALIC) {
        font.style = gpui::FontStyle::Italic;
    }
    TextRun {
        len,
        font,
        color: foreground.into(),
        background_color: background.map(Hsla::from),
        underline: cell
            .flags
            .intersects(Flags::ALL_UNDERLINES)
            .then(|| gpui::UnderlineStyle {
                thickness: px(1.),
                color: Some(foreground.into()),
                wavy: cell.flags.contains(Flags::UNDERCURL),
            }),
        strikethrough: cell
            .flags
            .contains(Flags::STRIKEOUT)
            .then(|| gpui::StrikethroughStyle {
                thickness: px(1.),
                color: Some(foreground.into()),
            }),
    }
}

/// ANSI colours come from the theme tokens, so the terminal follows light and dark.
fn color(color: Color, theme: &Theme) -> Rgba {
    match color {
        Color::Spec(rgb) => gpui::rgb(u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b])),
        Color::Indexed(index @ 0..=15) => ansi(usize::from(index), theme),
        Color::Indexed(index @ 16..=231) => {
            let level = |step: u8| {
                if step == 0 {
                    0
                } else {
                    55 + 40 * u32::from(step)
                }
            };
            let index = index - 16;
            gpui::rgb(level(index / 36) << 16 | level(index / 6 % 6) << 8 | level(index % 6))
        }
        Color::Indexed(index) => {
            let gray = 8 + 10 * u32::from(index - 232);
            gpui::rgb(gray << 16 | gray << 8 | gray)
        }
        Color::Named(
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor,
        ) => theme.text,
        Color::Named(NamedColor::DimForeground) => theme.text_muted,
        Color::Named(NamedColor::Background) => theme.bg,
        Color::Named(named) => ansi(
            match named as usize {
                index @ 0..=15 => index,
                index @ 259..=266 => index - 259,
                _ => 7,
            },
            theme,
        ),
    }
}

fn ansi(index: usize, theme: &Theme) -> Rgba {
    match index {
        0 => theme.border_strong,
        1 | 9 => theme.status_error,
        2 | 10 => theme.status_running,
        3 | 11 => theme.status_waiting,
        4 | 12 => theme.accent,
        5 | 13 => theme.seat_tones[2],
        6 | 14 => theme.seat_tones[1],
        7 => theme.text_muted,
        8 => theme.text_faint,
        _ => theme.text,
    }
}

/// Bytes a shell expects for a key press; `None` leaves the key to the app.
fn key_bytes(keystroke: &Keystroke, mode: &TermMode) -> Option<Cow<'static, [u8]>> {
    let modifiers = keystroke.modifiers;
    if modifiers.platform || modifiers.function {
        return None;
    }
    let application_cursor = mode.contains(TermMode::APP_CURSOR);
    let cursor = |letter: &'static str, application: &'static str| {
        Cow::Borrowed(if application_cursor {
            application
        } else {
            letter
        })
    };
    let named: Option<Cow<'static, str>> = match keystroke.key.as_str() {
        "enter" => Some("\r".into()),
        "tab" if modifiers.shift => Some("\x1b[Z".into()),
        "tab" => Some("\t".into()),
        "escape" => Some("\x1b".into()),
        "backspace" => Some("\x7f".into()),
        "left" if modifiers.alt => Some("\x1bb".into()),
        "right" if modifiers.alt => Some("\x1bf".into()),
        "up" => Some(cursor("\x1b[A", "\x1bOA")),
        "down" => Some(cursor("\x1b[B", "\x1bOB")),
        "right" => Some(cursor("\x1b[C", "\x1bOC")),
        "left" => Some(cursor("\x1b[D", "\x1bOD")),
        "home" => Some(cursor("\x1b[H", "\x1bOH")),
        "end" => Some(cursor("\x1b[F", "\x1bOF")),
        "pageup" => Some("\x1b[5~".into()),
        "pagedown" => Some("\x1b[6~".into()),
        "delete" => Some("\x1b[3~".into()),
        _ => None,
    };
    if let Some(named) = named {
        return Some(Cow::Owned(named.into_owned().into_bytes()));
    }
    if modifiers.control {
        let key = keystroke.key.as_bytes();
        return match key {
            [letter @ b'a'..=b'z'] => Some(Cow::Owned(vec![letter & 0x1f])),
            b"space" => Some(Cow::Borrowed(&[0])),
            _ => None,
        };
    }
    // Option is Meta: ESC plus the unmodified key, not the composed character (Option-B is `ESC b`, not `ESC ∫`).
    if modifiers.alt {
        let key = match keystroke.key.as_str() {
            "space" => " ",
            key if key.chars().count() == 1 => key,
            _ => return None,
        };
        return Some(Cow::Owned([b"\x1b", key.as_bytes()].concat()));
    }
    let text = keystroke.key_char.as_deref()?;
    Some(Cow::Owned(text.as_bytes().to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_letter_sends_escape_and_the_plain_key() {
        let option_b = Keystroke {
            key: "b".into(),
            key_char: Some("∫".into()),
            modifiers: gpui::Modifiers::alt(),
        };
        assert_eq!(
            key_bytes(&option_b, &TermMode::empty()).as_deref(),
            Some(&b"\x1bb"[..])
        );
    }
}
