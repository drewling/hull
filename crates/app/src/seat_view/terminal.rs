//! Bottom terminal panel: a login shell in the seat's working folder.
//!
//! `alacritty_terminal` owns the PTY, the escape-sequence parser and the grid; this file turns
//! its grid into GPUI text and key presses into bytes. The app shell keeps each seat's
//! [`TerminalSession`] while Hull runs, so switching seats hides the panel and leaves the shell
//! running.

use std::{
    borrow::Cow,
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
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
use gpui_component::IconName;
use gpui_component::{
    ActiveTheme as _,
    input::{Copy, Paste},
    tooltip::Tooltip,
};
use gpui_kit::TestSupportExt as _;
use tokio::sync::mpsc;

use super::SeatView;
use crate::components::resize_divider;
use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, FILE_DIVIDER_HIT_WIDTH, META_SIZE, TERMINAL_CARET_HEIGHT,
    TERMINAL_DIM_OPACITY, TERMINAL_HEADER_HEIGHT, TERMINAL_LINE_HEIGHT, Theme, spacing,
};

type Term = alacritty_terminal::Term<Events>;

/// Whole panel, header included.
const DEFAULT_HEIGHT: f32 = 240.0;
const MIN_HEIGHT: f32 = 120.0;
const SCROLLBACK_LINES: usize = 10_000;

gpui::actions!(
    hull_terminal,
    [
        ResizeUp,
        ResizeDown,
        FocusComposer,
        NewTerminalTab,
        CloseTerminalTab,
        NextTerminalTab,
        PreviousTerminalTab
    ]
);

/// Terminal shortcuts use Command on Mac and Control-Shift on Windows, leaving Control-C, T and W
/// available to the shell. Tab and Shift-Tab reach the shell; Control-Tab returns to the composer.
pub(crate) fn terminal_bindings() -> [KeyBinding; 11] {
    fn primary(mac: &'static str, windows: &'static str) -> &'static str {
        if cfg!(windows) { windows } else { mac }
    }
    [
        KeyBinding::new("ctrl-tab", FocusComposer, Some("Terminal")),
        KeyBinding::new("tab", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("shift-tab", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("up", ResizeUp, Some("TerminalDivider")),
        KeyBinding::new("down", ResizeDown, Some("TerminalDivider")),
        KeyBinding::new(primary("cmd-v", "ctrl-shift-v"), Paste, Some("Terminal")),
        KeyBinding::new(primary("cmd-c", "ctrl-shift-c"), Copy, Some("Terminal")),
        KeyBinding::new(
            primary("cmd-t", "ctrl-shift-t"),
            NewTerminalTab,
            Some("Terminal"),
        ),
        KeyBinding::new(
            primary("cmd-w", "ctrl-shift-w"),
            CloseTerminalTab,
            Some("Terminal"),
        ),
        KeyBinding::new(
            primary("cmd-shift-]", "ctrl-shift-]"),
            NextTerminalTab,
            Some("Terminal"),
        ),
        KeyBinding::new(
            primary("cmd-shift-[", "ctrl-shift-["),
            PreviousTerminalTab,
            Some("Terminal"),
        ),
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
struct Events {
    sender: mpsc::UnboundedSender<Event>,
    wake_pending: Arc<AtomicBool>,
}

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        if matches!(&event, Event::Wakeup) && self.wake_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        // The receiver is gone only when the session ended; there is nobody left to tell.
        self.sender.send(event).ok();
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
    /// The folder for the header, with the home folder shown as `~`.
    label: SharedString,
    size: Cell<(usize, usize)>,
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
    fn spawn(
        folder: PathBuf,
        env: std::collections::HashMap<String, String>,
        cx: &mut App,
    ) -> std::io::Result<Entity<Self>> {
        let (sender, mut received) = mpsc::unbounded_channel();
        let events = Events {
            sender,
            wake_pending: Arc::new(AtomicBool::new(false)),
        };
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
        let home = std::env::home_dir();
        let label = match home
            .as_deref()
            .and_then(|home| folder.strip_prefix(home).ok())
        {
            Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
            Some(rest) => format!("~/{}", rest.display()),
            None => folder.display().to_string(),
        };
        let pty = tty::new(
            &tty::Options {
                working_directory: Some(folder),
                env,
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
            events.clone(),
        )));
        let wake_pending = events.wake_pending.clone();
        let event_loop = EventLoop::new(term.clone(), events, pty, false, false)?;
        let input = event_loop.channel();
        event_loop.spawn();
        Ok(cx.new(|cx| {
            let reply = input.clone();
            let events = cx.spawn(async move |session, cx| {
                while let Some(event) = received.recv().await {
                    let updated = match event {
                        Event::Wakeup => {
                            wake_pending.store(false, Ordering::Release);
                            session.update(cx, |_, cx| cx.notify())
                        }
                        Event::PtyWrite(text) => {
                            reply.send(Msg::Input(Cow::Owned(text.into_bytes()))).ok();
                            continue;
                        }
                        Event::Exit | Event::ChildExit(_) => {
                            session.update(cx, |_, cx| cx.emit(TerminalExited))
                        }
                        _ => continue,
                    };
                    if updated.is_err() {
                        break;
                    }
                }
            });
            Self {
                term,
                input,
                label: label.into(),
                size: Cell::new((80, 24)),
                _events: events,
            }
        }))
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        {
            let mut term = self.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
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
}

/// One seat's terminals, the sessions behind its tabs. The app shell keeps it while Hull runs;
/// it emits `TerminalExited` when the last shell ends.
pub(crate) struct TerminalTabs {
    tabs: Vec<Tab>,
    active: usize,
    /// Numbers the next tab; closed tabs do not give theirs back.
    next_number: usize,
    /// The panel's height, kept so the seat's panel returns at the size it was left.
    height: Cell<f32>,
    /// Whether a terminal, not the composer, last had the seat's keyboard focus.
    focused: Cell<bool>,
}

struct Tab {
    number: usize,
    session: Entity<TerminalSession>,
    _exited: gpui::Subscription,
}

impl EventEmitter<TerminalExited> for TerminalTabs {}

impl TerminalTabs {
    fn new(session: Entity<TerminalSession>, cx: &mut Context<Self>) -> Self {
        let mut tabs = Self {
            tabs: Vec::new(),
            active: 0,
            next_number: 1,
            height: Cell::new(DEFAULT_HEIGHT),
            focused: Cell::new(false),
        };
        tabs.add(session, cx);
        tabs
    }

    /// Opens `session` as the newest tab and selects it.
    fn add(&mut self, session: Entity<TerminalSession>, cx: &mut Context<Self>) {
        let exited = cx.subscribe(&session, |tabs, session, _: &TerminalExited, cx| {
            if let Some(index) = tabs.index_of(&session) {
                tabs.close(index, cx);
            }
        });
        self.tabs.push(Tab {
            number: self.next_number,
            session,
            _exited: exited,
        });
        self.next_number += 1;
        self.active = self.tabs.len() - 1;
        cx.notify();
    }

    /// Ends the tab's shell. Closing the last tab ends the terminal.
    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            cx.emit(TerminalExited);
        } else if self.active > index || self.active == self.tabs.len() {
            self.active -= 1;
        }
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() && self.active != index {
            self.active = index;
            cx.notify();
        }
    }

    fn index_of(&self, session: &Entity<TerminalSession>) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.session == *session)
    }

    /// `None` in the window between the last tab closing and the panel being dropped.
    fn active_session(&self) -> Option<&Entity<TerminalSession>> {
        self.tabs.get(self.active).map(|tab| &tab.session)
    }
}

/// A seat view's panel over its seat's terminals.
pub(super) struct TerminalPanel {
    pub(super) tabs: Entity<TerminalTabs>,
    /// One screen per tab, created as the tab opens.
    grids: Vec<(Entity<TerminalSession>, Entity<TerminalGrid>)>,
    composer: FocusHandle,
    pub(super) resize_focus: FocusHandle,
    tab_scroll: gpui::ScrollHandle,
    /// Focus the terminal when the panel is next drawn; a rebuilt view may not be drawn yet.
    refocus: bool,
    _subscriptions: Vec<gpui::Subscription>,
}

impl TerminalPanel {
    /// Shows every tab of `tabs`, focusing the terminal on its first draw when it last had the
    /// seat's focus.
    fn attach(
        tabs: Entity<TerminalTabs>,
        composer: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<SeatView>,
    ) -> Self {
        let typing = tabs.clone();
        let refocus = tabs.read(cx).focused.get();
        let mut panel = Self {
            tabs: tabs.clone(),
            grids: Vec::new(),
            composer: composer.clone(),
            resize_focus: cx.focus_handle().tab_stop(true),
            tab_scroll: gpui::ScrollHandle::new(),
            refocus,
            _subscriptions: vec![
                cx.on_focus_in(composer, window, move |_, _, cx| {
                    typing.read(cx).focused.set(false);
                }),
                cx.subscribe_in(&tabs, window, |view, _, _: &TerminalExited, window, cx| {
                    view.close_terminal(window, cx);
                }),
                cx.observe(&tabs, |view, tabs, cx| {
                    if let Some(panel) = &mut view.terminal {
                        panel.sync_grids(tabs.read(cx));
                    }
                }),
            ],
        };
        let sessions: Vec<_> = tabs
            .read(cx)
            .tabs
            .iter()
            .map(|tab| tab.session.clone())
            .collect();
        for session in sessions {
            panel.add_grid(session, window, cx);
        }
        panel
    }

    fn add_grid(
        &mut self,
        session: Entity<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<SeatView>,
    ) {
        let focus = cx.focus_handle().tab_stop(true);
        let tabs = self.tabs.clone();
        self._subscriptions
            .push(cx.on_focus(&focus, window, move |_, _, cx| {
                tabs.read(cx).focused.set(true);
            }));
        let composer = self.composer.clone();
        let grid = cx.new(|cx| TerminalGrid {
            session: session.clone(),
            focus,
            composer,
            scroll_remainder: 0.,
            metrics: Rc::default(),
            _redraw: cx.observe(&session, |_, _, cx| cx.notify()),
        });
        self.grids.push((session, grid));
    }

    /// Forgets the screens of tabs that have ended.
    fn sync_grids(&mut self, tabs: &TerminalTabs) {
        self.grids
            .retain(|(session, _)| tabs.index_of(session).is_some());
    }

    fn active_grid(&self, cx: &App) -> Option<&Entity<TerminalGrid>> {
        let active = self.tabs.read(cx).active_session()?;
        self.grids
            .iter()
            .find(|(session, _)| session == active)
            .map(|(_, grid)| grid)
    }

    /// Focus listeners fire only for drawn elements, so a focus made before the first draw is
    /// recorded here.
    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.tabs.read(cx).focused.set(true);
        if let Some(focus) = self.active_grid(cx).map(|grid| grid.read(cx).focus.clone()) {
            focus.focus(window, cx);
        }
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.grids
            .iter()
            .any(|(_, grid)| grid.read(cx).focus.contains_focused(window, cx))
    }
}

/// The shell's screen. Its own view, so each PTY wakeup redraws only the grid, not the seat.
struct TerminalGrid {
    session: Entity<TerminalSession>,
    focus: FocusHandle,
    composer: FocusHandle,
    scroll_remainder: f32,
    /// The grid's origin and cell width as last laid out, to turn the pointer into a cell.
    metrics: Rc<Cell<(gpui::Point<Pixels>, Pixels)>>,
    _redraw: gpui::Subscription,
}

impl TerminalGrid {
    /// Starts a selection at `position`, or extends it while dragging. A click without a drag
    /// only clears the old selection.
    fn select(&mut self, position: gpui::Point<Pixels>, start: bool, cx: &mut Context<Self>) {
        let (origin, cell_width) = self.metrics.get();
        if cell_width <= px(0.) {
            return;
        }
        let x = f32::from(position.x - origin.x - px(spacing::MD)).max(0.);
        let y = f32::from(position.y - origin.y - px(spacing::SM)).max(0.);
        let (cell_width, scaled) = (f32::from(cell_width), x / f32::from(cell_width));
        let mut term = self.session.read(cx).term.lock();
        let column = (scaled.floor() as usize).min(term.columns().saturating_sub(1));
        let row = ((y / TERMINAL_LINE_HEIGHT).floor() as i32).min(term.screen_lines() as i32 - 1);
        let point = Point::new(
            Line(row - term.grid().display_offset() as i32),
            Column(column),
        );
        let side = if x - column as f32 * cell_width > cell_width / 2. {
            Side::Right
        } else {
            Side::Left
        };
        match (&mut term.selection, start) {
            (Some(selection), false) => selection.update(point, side),
            _ => {
                term.selection = start.then(|| Selection::new(SelectionType::Simple, point, side));
            }
        }
        drop(term);
        cx.notify();
    }
}

impl Render for TerminalGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let font = gpui::font(cx.theme().mono_font_family.clone());
        let font_id = window.text_system().resolve_font(&font);
        let Ok(cell_width) = window
            .text_system()
            .advance(font_id, px(BODY_SIZE), 'm')
            .map(|size| size.width)
        else {
            return div().into_any_element();
        };
        let focused = self.focus.contains_focused(window, cx);
        let (rows, caret, text) = {
            let term = self.session.read(cx).term.lock();
            grid_rows(&term, &theme, &font, focused, cx.theme().selection)
        };
        let session = self.session.clone();
        let metrics = self.metrics.clone();
        div()
            .id("terminal-grid")
            .test_support()
            .key_context("Terminal")
            .track_focus(&self.focus)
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
            .line_height(px(TERMINAL_LINE_HEIGHT))
            .text_color(theme.text)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let session = this.session.read(cx);
                // Copy the mode out: `write` takes the same lock, which is not reentrant.
                let mode = *session.term.lock().mode();
                if let Some(bytes) = key_bytes(&event.keystroke, &mode) {
                    session.write(bytes);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    this.session.read(cx).paste(&text);
                }
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                // No selection leaves Copy a no-op; Control-C still reaches the shell as ETX.
                let text = this.session.read(cx).term.lock().selection_to_string();
                if let Some(text) = text.filter(|text| !text.is_empty()) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.select(event.position, true, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if event.dragging() {
                    this.select(event.position, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusComposer, window, cx| {
                this.composer.focus(window, cx);
            }))
            .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, cx| {
                let total = this.scroll_remainder
                    + f32::from(event.delta.pixel_delta(px(TERMINAL_LINE_HEIGHT)).y)
                        / TERMINAL_LINE_HEIGHT;
                let lines = total.trunc();
                this.scroll_remainder = total - lines;
                this.session
                    .read(cx)
                    .term
                    .lock()
                    .scroll_display(Scroll::Delta(lines as i32));
                cx.notify();
            }))
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let inner = bounds.size.width - px(2. * spacing::MD);
                        let columns = (inner / cell_width).floor().max(2.) as usize;
                        let lines = ((bounds.size.height - px(2. * spacing::SM))
                            / px(TERMINAL_LINE_HEIGHT))
                        .floor()
                        .max(1.) as usize;
                        metrics.set((bounds.origin, cell_width));
                        session.read(cx).resize(columns, lines);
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
                        + point.line.0 as f32 * TERMINAL_LINE_HEIGHT
                        + (TERMINAL_LINE_HEIGHT - TERMINAL_CARET_HEIGHT) / 2.))
                    .w(cell_width)
                    .h(px(TERMINAL_CARET_HEIGHT));
                if focused {
                    caret.bg(theme.text)
                } else {
                    caret.border_1().border_color(theme.text_faint)
                }
            }))
            .children(rows.into_iter().map(|(text, runs)| {
                div()
                    .h(px(TERMINAL_LINE_HEIGHT))
                    .flex_none()
                    .whitespace_nowrap()
                    .child(StyledText::new(text).with_runs(runs))
            }))
            .into_any_element()
    }
}

impl SeatView {
    /// Opens the seat's terminal, or focuses it when it is already open.
    pub(crate) fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.focus(window, cx);
            return;
        }
        self.spawn_terminal(window, cx);
    }

    /// Opens another tab in the seat's working folder.
    fn new_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spawn_terminal(window, cx);
    }

    /// Starts a shell in the seat's working folder as the seat's first terminal, or as a new tab
    /// beside the open ones.
    fn spawn_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(project), seat) = (self.target.project, self.target.seat) else {
            return;
        };
        let data = self.data.clone();
        let target = self.target;
        self.terminal_task = Some(cx.spawn_in(window, async move |this, cx| {
            let launch = data.terminal_environment_after_capture().await;
            let folder = data.seat_working_directory(project, seat).await;
            this.update_in(cx, |this, window, cx| {
                if this.target != target {
                    return;
                }
                let spawned = launch.and_then(|env| {
                    TerminalSession::spawn(folder?, env, cx).map_err(|e| e.to_string())
                });
                match spawned {
                    Ok(session) => this.attach_session(session, window, cx),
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

    fn attach_session(
        &mut self,
        session: Entity<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(terminal) = &mut self.terminal {
            terminal
                .tabs
                .update(cx, |tabs, cx| tabs.add(session.clone(), cx));
            terminal.add_grid(session, window, cx);
            terminal.focus(window, cx);
            return;
        }
        let tabs = cx.new(|cx| TerminalTabs::new(session, cx));
        let composer = self.editor.read(cx).focus_handle(cx);
        let terminal = TerminalPanel::attach(tabs.clone(), &composer, window, cx);
        terminal.focus(window, cx);
        self.terminal = Some(terminal);
        cx.emit(super::SeatViewEvent::TerminalOpened(tabs));
    }

    /// Shows the seat's running terminals at their last height when its view is rebuilt, with
    /// focus back in the terminal if it had it.
    pub(crate) fn restore_terminal(
        &mut self,
        tabs: Entity<TerminalTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal.is_none() {
            let composer = self.editor.read(cx).focus_handle(cx);
            self.terminal = Some(TerminalPanel::attach(tabs, &composer, window, cx));
            cx.notify();
        }
    }

    /// Ends the seat's terminals: the app shell drops its handle on `TerminalClosed`. Typing goes
    /// back to the composer only if a terminal had focus, not when a palette or dialog does.
    pub(super) fn close_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .terminal
            .as_ref()
            .is_some_and(|terminal| terminal.has_focus(window, cx));
        if self.end_terminal(cx) && focused {
            self.editor.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// Ends the seat's terminals without moving focus, for a project that was archived or
    /// deleted.
    pub(crate) fn end_terminal(&mut self, cx: &mut Context<Self>) -> bool {
        if self.terminal.take().is_none() {
            return false;
        }
        cx.emit(super::SeatViewEvent::TerminalClosed);
        cx.notify();
        true
    }

    /// Ends one tab's shell. The last tab takes the panel with it, through `TerminalExited`.
    fn close_terminal_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        terminal.tabs.update(cx, |tabs, cx| tabs.close(index, cx));
        // Closing the last tab drops the panel and refocuses the composer through `TerminalExited`.
        if let Some(terminal) = self
            .terminal
            .as_ref()
            .filter(|t| !t.tabs.read(cx).tabs.is_empty())
        {
            terminal.focus(window, cx);
        }
    }

    fn select_terminal_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.tabs.update(cx, |tabs, cx| tabs.select(index, cx));
            terminal.focus(window, cx);
        }
    }

    /// Moves the selection by `step` tabs, wrapping around the ends.
    fn step_terminal_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        let tabs = terminal.tabs.read(cx);
        let count = tabs.tabs.len() as isize;
        if count == 0 {
            return;
        }
        let next = (tabs.active as isize + step).rem_euclid(count) as usize;
        self.select_terminal_tab(next, window, cx);
    }

    fn terminal_max_height(window: &Window) -> f32 {
        (f32::from(window.viewport_size().height) * 0.7).max(MIN_HEIGHT)
    }

    fn resize_terminal_by(&mut self, delta: f32, window: &Window, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            let max = Self::terminal_max_height(window);
            let height = &terminal.tabs.read(cx).height;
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
        let max_height = Self::terminal_max_height(window);
        let terminal = self.terminal.as_mut()?;
        if std::mem::take(&mut terminal.refocus) {
            terminal.focus(window, cx);
        }
        let height = terminal.tabs.read(cx).height.get().min(max_height);
        let grid = terminal.active_grid(cx)?.clone();
        let resize_focus = terminal.resize_focus.clone();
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
                .on_drag_move(cx.listener(
                    |this, event: &gpui::DragMoveEvent<TerminalResize>, window, cx| {
                        let position = event.event.position.y;
                        let delta = f32::from(event.drag(cx).0.replace(position) - position);
                        this.resize_terminal_by(delta, window, cx);
                    },
                ))
                .on_action(cx.listener(|this, _: &NewTerminalTab, window, cx| {
                    this.new_terminal_tab(window, cx);
                }))
                .on_action(cx.listener(|this, _: &CloseTerminalTab, window, cx| {
                    if let Some(terminal) = &this.terminal {
                        let active = terminal.tabs.read(cx).active;
                        this.close_terminal_tab(active, window, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &NextTerminalTab, window, cx| {
                    this.step_terminal_tab(1, window, cx);
                }))
                .on_action(cx.listener(|this, _: &PreviousTerminalTab, window, cx| {
                    this.step_terminal_tab(-1, window, cx);
                }))
                .child(self.terminal_divider(&resize_focus, window, cx))
                .child(self.terminal_header(&theme, cx))
                .child(grid),
        )
    }

    fn terminal_divider(
        &self,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        resize_divider(
            "resize-terminal",
            "Resize terminal",
            gpui::Axis::Vertical,
            focus,
            window,
            cx,
            |handle| {
                handle.on_drag(TerminalResize(Rc::default()), |drag, _, window, cx| {
                    drag.0.set(window.mouse_position().y);
                    cx.new(|_| drag.clone())
                })
            },
        )
        .key_context("TerminalDivider")
        .absolute()
        .top(px(-FILE_DIVIDER_HIT_WIDTH / 2.))
        .left_0()
        .on_action(cx.listener(|this, _: &ResizeUp, window, cx| {
            this.resize_terminal_by(spacing::SM, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ResizeDown, window, cx| {
            this.resize_terminal_by(-spacing::SM, window, cx);
        }))
    }

    fn terminal_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        use crate::components::{ActionSize, ActionVariant, action_button, quiet_icon_action};

        let Some(terminal) = &self.terminal else {
            return div();
        };
        let tabs = terminal.tabs.read(cx);
        let active = tabs.active;
        let closable = tabs.tabs.len() > 1;
        let folder = tabs
            .active_session()
            .map(|session| session.read(cx).label.clone())
            .unwrap_or_default();
        let numbers: Vec<_> = tabs.tabs.iter().map(|tab| tab.number).collect();
        let strip = div()
            .id("terminal-tabs")
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .overflow_x_scroll()
            .track_scroll(&terminal.tab_scroll)
            .children(numbers.into_iter().enumerate().map(|(index, number)| {
                let selected = index == active;
                div()
                    .id(("terminal-tab", index))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XXS))
                    .child(
                        action_button(
                            ("terminal-tab-select", index),
                            ActionVariant::Default,
                            ActionSize::Small,
                        )
                        .label(format!("Terminal {number}"))
                        .text_size(px(META_SIZE))
                        .when(selected, |button| button.bg(theme.selected))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.select_terminal_tab(index, window, cx);
                            },
                        )),
                    )
                    .when(selected && closable, |tab| {
                        tab.child(
                            quiet_icon_action(
                                ("close-terminal-tab", index),
                                IconName::Close,
                                ("Close tab", format!("Close Terminal {number}")),
                                cx,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.close_terminal_tab(index, window, cx);
                                },
                            )),
                        )
                    })
            }));
        terminal.tab_scroll.scroll_to_item(active);
        div()
            .relative()
            .h(px(TERMINAL_HEADER_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .px(px(spacing::XS))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(theme.border),
            )
            .child(strip)
            .child(
                quiet_icon_action(
                    "new-terminal-tab",
                    IconName::Plus,
                    ("New terminal", "New terminal"),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.new_terminal_tab(window, cx);
                })),
            )
            .child(
                div()
                    .id("terminal-folder")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .tooltip(|window, cx| {
                        Tooltip::new("Control-Tab moves focus back to the message box")
                            .build(window, cx)
                    })
                    .child(folder),
            )
            .child(
                quiet_icon_action(
                    "close-terminal",
                    IconName::Close,
                    ("Close terminal", "Close terminal"),
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.end_terminal(cx);
                    this.editor.read(cx).focus_handle(cx).focus(window, cx);
                })),
            )
    }
}

/// The character a cell draws; `None` for the spacer half of a wide character.
fn cell_char(cell: &alacritty_terminal::term::cell::Cell) -> Option<char> {
    if cell
        .flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    {
        None
    } else if cell.flags.contains(Flags::HIDDEN) {
        Some(' ')
    } else {
        Some(cell.c)
    }
}

type GridRow = (String, Vec<TextRun>);

/// The rows to draw, where the caret goes, and the screen as plain text for VoiceOver. Cells are
/// read straight from the grid under the lock; none is cloned into an intermediate grid.
fn grid_rows(
    term: &Term,
    theme: &Theme,
    font: &gpui::Font,
    focused: bool,
    selection_color: Hsla,
) -> (Vec<GridRow>, Option<Point>, String) {
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let cursor = (content.display_offset == 0 && content.cursor.shape != CursorShape::Hidden)
        .then_some(content.cursor.point);
    let mut lines = vec![(String::new(), Vec::<TextRun>::new()); term.screen_lines()];
    for cell in content.display_iter {
        let Some((text, runs)) = usize::try_from(cell.point.line.0 + offset)
            .ok()
            .and_then(|row| lines.get_mut(row))
        else {
            continue;
        };
        let Some(character) = cell_char(cell.cell) else {
            continue;
        };
        let text_start = text.len();
        text.push(character);
        if !cell.cell.flags.contains(Flags::HIDDEN) {
            text.extend(cell.cell.zerowidth().into_iter().flatten());
        }
        let under_caret = focused && cursor == Some(cell.point);
        let mut run = text_run(cell.cell, text.len() - text_start, under_caret, theme, font);
        if content
            .selection
            .is_some_and(|range| range.contains(cell.point))
        {
            run.background_color = Some(selection_color);
        }
        match runs.last_mut() {
            Some(last) if same_style(last, &run) => last.len += run.len,
            _ => runs.push(run),
        }
    }
    let screen = lines
        .iter()
        .map(|(text, _)| text.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    (lines, cursor, screen)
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
        foreground = foreground.opacity(TERMINAL_DIM_OPACITY);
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
    fn terminal_shortcuts_leave_windows_shell_control_keys_available() {
        let bindings = terminal_bindings();
        for (binding, (mac, windows)) in bindings[5..].iter().zip([
            ("cmd-v", "ctrl-shift-v"),
            ("cmd-c", "ctrl-shift-c"),
            ("cmd-t", "ctrl-shift-t"),
            ("cmd-w", "ctrl-shift-w"),
            ("cmd-shift-]", "ctrl-shift-]"),
            ("cmd-shift-[", "ctrl-shift-["),
        ]) {
            let stroke = Keystroke::parse(if cfg!(windows) { windows } else { mac }).unwrap();
            assert_eq!(binding.match_keystrokes(&[stroke]), Some(false));
        }
        #[cfg(windows)]
        for (binding, key) in [
            (&bindings[6], "ctrl-c"),
            (&bindings[7], "ctrl-t"),
            (&bindings[8], "ctrl-w"),
        ] {
            assert_eq!(
                binding.match_keystrokes(&[Keystroke::parse(key).unwrap()]),
                None
            );
        }
        #[cfg(windows)]
        assert_eq!(
            key_bytes(&Keystroke::parse("ctrl-c").unwrap(), &TermMode::empty()).as_deref(),
            Some(&b"\x03"[..])
        );
    }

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

    #[test]
    fn displayed_and_copied_text_include_combining_marks() {
        let (sender, _) = mpsc::unbounded_channel();
        let mut term = Term::new(
            Config::default(),
            &Size {
                columns: 4,
                lines: 1,
            },
            Events {
                sender,
                wake_pending: Arc::new(AtomicBool::new(false)),
            },
        );
        let cell = &mut term.grid_mut()[Line(0)][Column(0)];
        cell.c = 'e';
        cell.push_zerowidth('\u{301}');
        term.selection = Some(Selection::new(
            SelectionType::Simple,
            Point::new(Line(0), Column(0)),
            Side::Left,
        ));
        term.selection
            .as_mut()
            .unwrap()
            .update(Point::new(Line(0), Column(0)), Side::Right);
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (rows, _, screen) = grid_rows(
            &term,
            &theme,
            &gpui::font("Menlo"),
            false,
            theme.text.into(),
        );
        assert_eq!(screen, "e\u{301}");
        assert_eq!(rows[0].1[0].len, screen.len());
        assert_eq!(term.selection_to_string().as_deref(), Some("e\u{301}"));
    }
}
