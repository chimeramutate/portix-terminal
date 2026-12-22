#![forbid(unsafe_code)]
//! gpui view of a terminal session. Owns the `Session`: dropping the view
//! kills the child's process group.

use std::io;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use portix_ui::{self as ui, gpui};
use gpui::{
    App, ClipboardItem, Context, Div, FocusHandle, Focusable, Font, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, StyledText, Task, TextRun,
    TextSystem, Window, canvas, div, font, prelude::*, px, rgb, transparent_black,
};

use crate::event::Event;
use crate::grid::{Dimensions, Scroll};
use crate::index::{Column, Side};
use crate::portix::find::{self, clamp_font, font_change};
pub use crate::portix::find::FindStatus;
use crate::portix::keys::{Clip, clip_key, key_bytes};
use crate::portix::log_level::{Level, log_level_spans};
use crate::portix::mouse::{edge_scroll, selection_type, wheel_keys};
use crate::portix::paste::{Paste, paste};
use crate::portix::theme::{Theme, clamp_opacity};
use crate::portix::session::{Session, clamp_size};
use crate::selection::Selection;
use crate::term::cell::Flags;
use crate::term::search::Match;
use crate::term::{TermMode, viewport_to_point};
use crate::vte::ansi::{Color, CursorShape, Rgb};

const FONT: &str = "Menlo";

/// A piece of a row: ASCII text drawn as one shaped string, or a single
/// non-ASCII cell boxed to `span` cells so fallback-font glyphs can't shift
/// the grid.
#[derive(Debug, PartialEq)]
pub enum Segment {
    /// Text plus `(byte len, fg, bg)` runs.
    Text(String, Vec<(usize, Hsla, Hsla)>),
    /// Char, span in cells, fg, bg.
    Cell(char, usize, Hsla, Hsla),
}

/// Splits one row into segments, dropping wide-char spacer cells and
/// merging same-styled ASCII neighbors into runs.
pub fn render_line(cells: &[(char, Flags, Hsla, Hsla)]) -> Vec<Segment> {
    let mut out = Vec::new();
    for &(c, flags, fg, bg) in cells {
        if flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        if !c.is_ascii() {
            let span = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            out.push(Segment::Cell(c, span, fg, bg));
            continue;
        }
        if !matches!(out.last(), Some(Segment::Text(..))) {
            out.push(Segment::Text(String::new(), Vec::new()));
        }
        let Some(Segment::Text(text, runs)) = out.last_mut() else { unreachable!() };
        text.push(c);
        match runs.last_mut() {
            Some((len, f, b)) if *f == fg && *b == bg => *len += 1,
            _ => runs.push((1, fg, bg)),
        }
    }
    out
}

/// Cell width and height for `font` at `size`.
fn cell_metrics(ts: &TextSystem, font: &Font, size: Pixels) -> (Pixels, Pixels) {
    let id = ts.resolve_font(font);
    let cell_w = ts.advance(id, size, 'm').map(|s| s.width).unwrap_or(size * 0.6);
    let cell_h = (ts.ascent(id, size) + ts.descent(id, size).abs()).ceil();
    (cell_w, cell_h)
}

fn hsla(c: Rgb) -> Hsla {
    rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into()
}

fn color(theme: &Theme, c: Color) -> Hsla {
    hsla(match c {
        Color::Named(n) => theme.rgb(n as usize),
        Color::Indexed(i) => theme.rgb(i as usize),
        Color::Spec(rgb) => rgb,
    })
}

/// First 3 lines with control characters stripped, for the paste preview,
/// plus a "+N more lines" line when the paste is longer.
fn preview(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let total = text.lines().count();
    let mut out: Vec<String> =
        text.lines().take(3).map(|l| l.chars().filter(|c| !c.is_control()).collect()).collect();
    if total > 3 {
        let n = total - 3;
        out.push(format!("+{n} more line{}", if n == 1 { "" } else { "s" }));
    }
    out
}

pub struct TerminalView {
    session: Session,
    theme: Theme,
    /// Of the background only; text stays opaque.
    opacity: f32,
    focus: FocusHandle,
    font: Font,
    font_size: Pixels,
    cell_w: Pixels,
    cell_h: Pixels,
    size: (usize, usize),
    /// Window position of the grid's top-left corner, from the last prepaint.
    origin: Point<Pixels>,
    scroll_acc: f32,
    /// Where the mouse is while a selection drag is on, and whether the
    /// timer that scrolls it past the grid's edge is running.
    drag: Option<Point<Pixels>>,
    autoscrolling: bool,
    exited: bool,
    /// Sanitized text of an unbracketed multi-line paste awaiting confirmation.
    pending_paste: Option<String>,
    /// macOS: Option+key sends ESC + the key, as Meta, instead of the
    /// character Option composes (Option+b would otherwise be "∫").
    option_as_meta: bool,
    /// Color log-level words (ERROR, WARN, ...) the program left uncolored.
    log_colors: bool,
    /// Set by zoom so the next layout resizes the PTY (new cell pixels) even
    /// when the grid dimensions come out the same.
    resize_pending: bool,
    /// Active find query ("" = none), its matches oldest first, the index of
    /// the current one, and the history size they were computed against.
    query: String,
    matches: Vec<Match>,
    current: usize,
    history: usize,
    /// Output arrived since the last full re-search, and when that ran.
    find_dirty: bool,
    last_find: Instant,
    _pump: Task<()>,
}

impl TerminalView {
    pub fn new(
        program: &str,
        args: &[String],
        font_size: f32,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> io::Result<Self> {
        let (session, rx) = Session::spawn(program, args, 80, 24)?;
        Ok(Self::from_session(session, rx, font_size, window, cx))
    }

    /// Wraps an already spawned session, so callers can handle a spawn error
    /// before creating the entity (`cx.new` cannot fail).
    pub fn from_session(
        session: Session,
        rx: Receiver<Event>,
        font_size: f32,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let (cols, lines) = (80, 24);
        let font = font(FONT);
        let font_size = px(clamp_font(font_size));
        let (cell_w, cell_h) = cell_metrics(window.text_system(), &font, font_size);
        let focus = cx.focus_handle();
        window.focus(&focus);
        Self {
            session,
            theme: Theme::default(),
            opacity: 1.,
            focus,
            font,
            font_size,
            cell_w,
            cell_h,
            size: (cols, lines),
            origin: Point::default(),
            scroll_acc: 0.,
            drag: None,
            autoscrolling: false,
            exited: false,
            pending_paste: None,
            option_as_meta: true,
            log_colors: true,
            resize_pending: false,
            query: String::new(),
            matches: Vec::new(),
            current: 0,
            history: 0,
            find_dirty: false,
            last_find: Instant::now(),
            _pump: Self::pump(rx, cx),
        }
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    pub fn set_option_as_meta(&mut self, on: bool) {
        self.option_as_meta = on;
    }

    /// Colors ERROR, WARN, INFO and DEBUG words where the program did not
    /// color them, in any program (less, vi, tail). On by default.
    pub fn set_log_colors(&mut self, on: bool, cx: &mut Context<'_, Self>) {
        self.log_colors = on;
        cx.notify();
    }

    pub fn theme(&self) -> Theme {
        self.theme
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<'_, Self>) {
        self.theme = theme;
        self.session.set_theme(theme);
        cx.notify();
    }

    /// Background opacity, clamped to 0.3..=1.0 so text never floats on nothing.
    /// Below 1 the window behind shows through, if the window is transparent.
    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<'_, Self>) {
        self.opacity = clamp_opacity(opacity);
        cx.notify();
    }

    pub fn font_size(&self) -> f32 {
        f32::from(self.font_size)
    }

    /// Clamps to 8.0..=48.0, recomputes cell size, relayouts (PTY resize follows from layout).
    /// No-op when the clamped size is unchanged (e.g. zooming past a bound).
    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<'_, Self>) {
        let Some(size) = font_change(self.font_size(), size) else { return };
        self.font_size = px(size);
        (self.cell_w, self.cell_h) = cell_metrics(cx.text_system(), &self.font, self.font_size);
        self.resize_pending = true;
        cx.notify();
    }

    /// Literal, case-insensitive search over scrollback + screen. Empty/whitespace query clears.
    /// Selects the match nearest the bottom (latest output) as current and scrolls it into view.
    /// The query stays active: matches are refreshed after output and resizes.
    pub fn find(&mut self, query: &str, cx: &mut Context<'_, Self>) -> FindStatus {
        let term = self.session.term().lock();
        self.matches = find::matches(&term, query);
        self.history = term.grid().history_size();
        drop(term);
        self.query = query.to_owned();
        self.current = self.matches.len().saturating_sub(1);
        self.reveal(cx)
    }

    /// Current position; changes without a call when output or a resize refreshes the matches.
    pub fn find_status(&self) -> FindStatus {
        let total = self.matches.len();
        FindStatus { current: if total == 0 { 0 } else { self.current + 1 }, total }
    }

    /// Re-runs the active query so matches follow output scrolling into
    /// history and reflow after a resize, keeping the same match current.
    fn refresh_find(&mut self) {
        self.find_dirty = false;
        self.last_find = Instant::now();
        if self.query.is_empty() {
            return;
        }
        let term = self.session.term().lock();
        (self.matches, self.current) =
            find::refresh(&term, &self.query, &self.matches, self.current, self.history);
        self.history = term.grid().history_size();
    }

    /// Per pump tick. New output shifts matches by the history growth (cheap)
    /// and schedules a full re-search, run at most every 100ms; it stays
    /// pending across idle ticks so the last output still gets one. Returns
    /// whether it re-searched (repaint) and whether one is still pending.
    // ponytail: full scrollback scan every 100ms during continuous output while
    // a query is active. Upgrade: search only the newly written lines.
    fn tick_find(&mut self, output: bool) -> (bool, bool) {
        if self.query.is_empty() {
            return (false, false);
        }
        if output {
            let history = self.session.term().lock().grid().history_size();
            // Shrunk = cleared; leave it to the re-search.
            if history > self.history {
                find::shift(&mut self.matches, (history - self.history) as i32);
                self.history = history;
            }
            self.find_dirty = true;
        }
        if self.find_dirty && self.last_find.elapsed() >= Duration::from_millis(100) {
            self.refresh_find();
            return (true, false);
        }
        (false, self.find_dirty)
    }

    /// Moves to the next newer match, wrapping.
    pub fn find_next(&mut self, cx: &mut Context<'_, Self>) -> FindStatus {
        self.current = find::step(self.current, self.matches.len(), true);
        self.reveal(cx)
    }

    /// Moves to the next older match, wrapping.
    pub fn find_prev(&mut self, cx: &mut Context<'_, Self>) -> FindStatus {
        self.current = find::step(self.current, self.matches.len(), false);
        self.reveal(cx)
    }

    pub fn clear_find(&mut self, cx: &mut Context<'_, Self>) {
        self.query.clear();
        self.matches.clear();
        self.current = 0;
        cx.notify();
    }

    /// Scrolls the current match into view and reports the position.
    fn reveal(&mut self, cx: &mut Context<'_, Self>) -> FindStatus {
        if let Some(m) = self.matches.get(self.current) {
            self.session.term().lock().scroll_to_point(*m.start());
        }
        cx.notify();
        self.find_status()
    }

    /// Drains PTY events and repaints at most once per wake. Replies are
    /// already written by the session's `Proxy`.
    // ponytail: 8ms polling even when idle; switch to an async channel if wakeups matter.
    fn pump(rx: Receiver<Event>, cx: &mut Context<'_, Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut find_pending = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let (mut dirty, mut exit, mut closed) = (false, false, false);
                loop {
                    match rx.try_recv() {
                        Ok(Event::Wakeup) => dirty = true,
                        Ok(Event::ChildExit(_)) => exit = true,
                        Ok(_) => {},
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            closed = true;
                            break;
                        },
                    }
                }
                if dirty || exit || find_pending {
                    let alive = this.update(cx, |v, cx| {
                        v.exited |= exit;
                        let (searched, pending) = v.tick_find(dirty);
                        if dirty || exit || searched {
                            cx.notify();
                        }
                        pending
                    });
                    match alive {
                        Ok(pending) => find_pending = pending,
                        Err(_) => return,
                    }
                }
                if closed {
                    return;
                }
            }
        })
    }

    fn mode(&self) -> TermMode {
        *self.session.term().lock().mode()
    }

    fn send(&mut self, bytes: Vec<u8>) {
        let mut term = self.session.term().lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        self.session.write(bytes);
    }

    /// Copies the selection, if there is one, as Copy in a menu does.
    pub fn copy(&self, cx: &mut Context<'_, Self>) {
        if let Some(s) = self.session.term().lock().selection_to_string() {
            cx.write_to_clipboard(ClipboardItem::new_string(s));
        }
    }

    /// Pastes the clipboard's text, as Paste in a menu does.
    pub fn paste(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste_text(&text, false, cx);
        }
    }

    fn paste_text(&mut self, text: &str, confirmed: bool, cx: &mut Context<'_, Self>) {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        match paste(text, bracketed, confirmed) {
            Paste::Write(bytes) => {
                self.pending_paste = None;
                self.send(bytes);
            },
            Paste::Confirm(clean) => self.pending_paste = Some(clean),
        }
        cx.notify();
    }

    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        if self.pending_paste.is_some() {
            if ks.key == "escape" {
                self.pending_paste = None;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        match clip_key(&ks.key, m.control, m.shift, m.platform, cfg!(target_os = "macos")) {
            Some(Clip::Copy) => {
                self.copy(cx);
                cx.stop_propagation();
                return;
            },
            Some(Clip::Paste) => {
                self.paste(cx);
                cx.stop_propagation();
                return;
            },
            // Other Cmd shortcuts belong to the app.
            None if m.platform => return,
            None => {},
        }
        // Ctrl-held keystrokes may arrive without key_char.
        let single = (ks.key.chars().count() == 1).then_some(ks.key.as_str());
        // Option+key on macOS: the key itself, not what Option composed.
        let meta = m.alt && self.option_as_meta && cfg!(target_os = "macos");
        let key_char = if meta { single } else { ks.key_char.as_deref().or(single) };
        let alt = m.alt && (meta || !cfg!(target_os = "macos"));
        let app_cursor = self.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = key_bytes(&ks.key, key_char, m.control, alt, m.shift, app_cursor) {
            self.send(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Grid point and cell side under a window position.
    fn grid_point(&self, pos: Point<Pixels>) -> (crate::index::Point, Side) {
        let rel = pos - self.origin;
        let x = (rel.x / self.cell_w).max(0.);
        let y = (rel.y / self.cell_h).max(0.);
        let col = (x as usize).min(self.size.0 - 1);
        let line = (y as usize).min(self.size.1 - 1);
        let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        let offset = self.session.term().lock().grid().display_offset();
        (viewport_to_point(offset, crate::index::Point::new(line, Column(col))), side)
    }

    /// Click: by character, Option+drag: a rectangle, double: a word,
    /// triple: a line; Shift+click extends the selection there is.
    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        window.focus(&self.focus);
        let (point, side) = self.grid_point(ev.position);
        let mut term = self.session.term().lock();
        match term.selection.as_mut() {
            Some(sel) if ev.modifiers.shift => sel.update(point, side),
            _ => term.selection = Some(Selection::new(selection_type(ev.click_count, ev.modifiers.alt), point, side)),
        }
        drop(term);
        self.drag = Some(ev.position);
        cx.notify();
    }

    /// From a window-wide listener, so a drag keeps selecting outside the view.
    fn drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        if self.drag.is_none() || ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        self.drag = Some(ev.position);
        self.extend_selection(ev.position);
        if !self.autoscrolling && self.edge_lines(ev.position) != 0 {
            self.autoscrolling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if !matches!(this.update(cx, |v, cx| v.autoscroll(cx)), Ok(true)) {
                        return;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn drag_end(&mut self) {
        self.drag = None;
        self.autoscrolling = false;
    }

    fn extend_selection(&self, pos: Point<Pixels>) {
        let (point, side) = self.grid_point(pos);
        if let Some(sel) = self.session.term().lock().selection.as_mut() {
            sel.update(point, side);
        }
    }

    fn edge_lines(&self, pos: Point<Pixels>) -> i32 {
        let top = f32::from(self.origin.y);
        let h = f32::from(self.cell_h);
        edge_scroll(f32::from(pos.y), top, top + h * self.size.1 as f32, h)
    }

    /// One tick of scrolling while a drag is past the edge; false stops it.
    fn autoscroll(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let lines = match self.drag {
            Some(pos) if self.autoscrolling => self.edge_lines(pos),
            _ => 0,
        };
        if lines == 0 {
            self.autoscrolling = false;
            return false;
        }
        self.session.term().lock().scroll_display(Scroll::Delta(lines));
        if let Some(pos) = self.drag {
            self.extend_selection(pos);
        }
        cx.notify();
        true
    }

    /// Scrollback in the shell; arrow keys in a full-screen program such as
    /// less or htop, which has none (Shift scrolls the view anyway).
    fn scroll(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.scroll_acc += ev.delta.pixel_delta(self.cell_h).y / self.cell_h;
        let lines = self.scroll_acc.trunc();
        if lines == 0. {
            return;
        }
        self.scroll_acc -= lines;
        let mode = self.mode();
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !ev.modifiers.shift {
            self.session.write(wheel_keys(lines as i32, mode.contains(TermMode::APP_CURSOR)));
        } else {
            self.session.term().lock().scroll_display(Scroll::Delta(lines as i32));
        }
        cx.notify();
    }

    fn jump_to_latest(&mut self, cx: &mut Context<'_, Self>) {
        self.session.term().lock().scroll_display(Scroll::Bottom);
        cx.notify();
    }

    /// Called from prepaint with the grid's bounds; resizes the PTY on change.
    fn layout(&mut self, origin: Point<Pixels>, width: Pixels, height: Pixels, cx: &mut Context<'_, Self>) {
        self.origin = origin;
        let dims = clamp_size((width / self.cell_w) as usize, (height / self.cell_h) as usize);
        let size = (dims.columns, dims.screen_lines);
        if size != self.size || self.resize_pending {
            self.size = size;
            self.resize_pending = false;
            let (w, h) = (f32::from(self.cell_w) as u16, f32::from(self.cell_h) as u16);
            self.session.resize(size.0, size.1, w, h);
            self.refresh_find();
            cx.notify();
        }
    }

    fn lines(&self) -> Vec<Div> {
        let term = self.session.term().lock();
        let content = term.renderable_content();
        let cursor = content.cursor;
        let show_cursor =
            content.mode.contains(TermMode::SHOW_CURSOR) && cursor.shape != CursorShape::Hidden;
        let mut rows: Vec<Vec<(char, Flags, Hsla, Hsla)>> = vec![Vec::new(); term.screen_lines()];
        // Matches touching the viewport, with whether each is the current one.
        // ponytail: `find` scans all scrollback under the term lock on the gpui
        // thread, and each cell below does a linear `visible.iter().find`; a
        // 1-char query over big scrollback means huge match counts. Upgrade:
        // cap matches, or bucket them into per-row column ranges.
        let top = -(content.display_offset as i32);
        let bottom = top + term.screen_lines() as i32 - 1;
        let visible: Vec<(&Match, bool)> = self
            .matches
            .iter()
            .enumerate()
            .filter(|(_, m)| m.end().line.0 >= top && m.start().line.0 <= bottom)
            .map(|(i, m)| (m, i == self.current))
            .collect();
        // Find hits are amber on every theme, light or dark.
        let amber: Hsla = rgb(ui::DARK.amber).into();
        let default_bg = hsla(self.theme.rgb(257));
        let default_fg = hsla(self.theme.rgb(256));
        // Dark text on the bright amber of the current hit, on any theme.
        let hit_text = if self.theme.is_light() { default_fg } else { default_bg };
        for item in content.display_iter {
            let Ok(row) = usize::try_from(item.point.line.0 + content.display_offset as i32) else {
                continue;
            };
            let cell = &item.cell;
            let (mut fg, mut bg) = (color(&self.theme, cell.fg), color(&self.theme, cell.bg));
            if cell.flags.contains(Flags::DIM) {
                fg = fg.opacity(0.7);
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let selected = content.selection.is_some_and(|s| s.contains(item.point));
            let at_cursor = show_cursor && item.point == cursor.point;
            if cell.flags.contains(Flags::INVERSE) ^ selected ^ at_cursor {
                std::mem::swap(&mut fg, &mut bg);
            }
            // The view's own background shows through, at its opacity.
            if bg == default_bg {
                bg = transparent_black();
            }
            // A hit sets its own text color too: the cell's may be swapped
            // (less's highlight, a selection) and vanish on the amber.
            match visible.iter().find(|(m, _)| m.contains(&item.point)) {
                Some((_, true)) => (fg, bg) = (hit_text, amber),
                Some((_, false)) => (fg, bg) = (default_fg, amber.opacity(0.35)),
                None => {},
            }
            if let Some(r) = rows.get_mut(row) {
                r.push((cell.c, cell.flags, fg, bg));
            }
        }
        if self.log_colors {
            self.color_log_levels(&mut rows);
        }
        rows.iter()
            .map(|cells| {
                div().flex().flex_none().h(self.cell_h).children(render_line(cells).into_iter().map(
                    |seg| match seg {
                        Segment::Text(text, runs) => {
                            let runs = runs
                                .into_iter()
                                .map(|(len, fg, bg)| TextRun {
                                    len,
                                    font: self.font.clone(),
                                    color: fg,
                                    background_color: Some(bg),
                                    underline: None,
                                    strikethrough: None,
                                })
                                .collect();
                            div().flex_none().child(StyledText::new(text).with_runs(runs))
                        },
                        Segment::Cell(c, span, fg, bg) => div()
                            .w(self.cell_w * span as f32)
                            .flex_none()
                            .overflow_hidden()
                            .text_color(fg)
                            .bg(bg)
                            .child(c.to_string()),
                    },
                ))
            })
            .collect()
    }

    /// Recolors log-level words in cells still in the default colors: the
    /// program did not color them, and they are not selected, under the
    /// cursor or a find hit (those change fg or bg above).
    fn color_log_levels(&self, rows: &mut [Vec<(char, Flags, Hsla, Hsla)>]) {
        let default_fg = hsla(self.theme.rgb(256));
        let mut text = String::new();
        for cells in rows {
            text.clear();
            text.extend(cells.iter().map(|c| c.0));
            for (range, level) in log_level_spans(&text) {
                let fg = match level {
                    Level::Error => hsla(self.theme.rgb(1)),
                    Level::Warn => hsla(self.theme.rgb(3)),
                    Level::Info => hsla(self.theme.rgb(12)),
                    Level::Debug => default_fg.opacity(0.7),
                };
                for cell in &mut cells[range] {
                    if cell.2 == default_fg && cell.3 == transparent_black() {
                        cell.2 = fg;
                    }
                }
            }
        }
    }

    fn paste_bar(&self, text: &str, window: &Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let p = ui::palette(window);
        let button = |id: &'static str, label: &'static str, bg: u32, fg: u32| {
            div().id(id).px_3().py_1().rounded_md().bg(rgb(bg)).text_color(rgb(fg)).child(label)
        };
        // Overlay: keeps the grid size (and the shell's winsize) unchanged.
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(p.surface))
            .border_b_1()
            .border_color(rgb(p.border))
            .text_color(rgb(p.text))
            .child("Paste multiple lines? They may run as commands.")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p_2()
                    .bg(rgb(p.surface_dark))
                    .text_color(rgb(p.muted))
                    .children(preview(text)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("paste-ok", "Paste", p.accent, p.bg).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(text) = this.pending_paste.take() {
                                this.paste_text(&text, true, cx);
                            }
                        },
                    )))
                    .child(button("paste-cancel", "Cancel", p.surface_card, p.text).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.pending_paste = None;
                            cx.notify();
                        }),
                    )),
            )
    }
}

impl TerminalView {
    /// While output keeps coming and the view is scrolled up to read, a way
    /// back to the newest line.
    fn latest_button(&self, window: &Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let p = ui::palette(window);
        div()
            .id("jump-latest")
            .absolute()
            .bottom_3()
            .right_4()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(p.surface_card))
            .border_1()
            .border_color(rgb(p.border))
            .text_color(rgb(p.text))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.jump_to_latest(cx)))
            .child("Latest ↓")
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let me = cx.entity();
        let measure = canvas(
            move |bounds, _, cx| {
                me.update(cx, |v, cx| v.layout(bounds.origin, bounds.size.width, bounds.size.height, cx))
            },
            {
                let me = cx.entity();
                move |_, _, window, _| {
                    let up = me.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            me.update(cx, |v, cx| v.drag_move(ev, cx));
                        }
                    });
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble && ev.button == MouseButton::Left {
                            up.update(cx, |v, _| v.drag_end());
                        }
                    });
                }
            },
        )
        .absolute()
        .size_full();
        let cell_h = self.cell_h;
        let scrolled_up = self.session.term().lock().grid().display_offset() > 0;
        let grid = div()
            .relative()
            .flex_1()
            .overflow_hidden()
            .child(measure)
            .children(self.lines())
            .when(self.exited, |d| {
                let exited = div().absolute().bottom_0().left_0().right_0().h(cell_h);
                d.child(exited.bg(hsla(self.theme.rgb(257)).opacity(self.opacity)).child("[process exited]"))
            });
        div()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(self.theme.rgb(257)).opacity(self.opacity))
            .text_color(hsla(self.theme.rgb(256)))
            .font_family(FONT)
            .text_size(self.font_size)
            .line_height(cell_h)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll_wheel(cx.listener(Self::scroll))
            .child(grid)
            .when(scrolled_up, |d| d.child(self.latest_button(window, cx)))
            .when_some(self.pending_paste.clone(), |d, text| d.child(self.paste_bar(&text, window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{black, blue, red};

    #[test]
    fn render_line_skips_wide_spacers() {
        let (a, b, c) = (red(), black(), blue());
        let cells = [
            ('漢', Flags::WIDE_CHAR, a, b),
            (' ', Flags::WIDE_CHAR_SPACER, a, b),
            ('x', Flags::empty(), c, b),
        ];
        assert_eq!(render_line(&cells), vec![
            Segment::Cell('漢', 2, a, b),
            Segment::Text("x".into(), vec![(1, c, b)]),
        ]);
    }

    #[test]
    fn render_line_isolates_non_ascii() {
        let (a, b, c) = (red(), black(), blue());
        let cells = [
            ('a', Flags::empty(), a, b),
            ('b', Flags::empty(), c, b),
            ('❯', Flags::empty(), a, b),
            ('c', Flags::empty(), a, b),
        ];
        assert_eq!(render_line(&cells), vec![
            Segment::Text("ab".into(), vec![(1, a, b), (1, c, b)]),
            Segment::Cell('❯', 1, a, b),
            Segment::Text("c".into(), vec![(1, a, b)]),
        ]);
    }

    #[test]
    fn preview_is_three_clean_lines() {
        assert_eq!(preview("a\x1bb\rc\rd\re"), vec!["ab", "c", "d", "+1 more line"]);
        assert_eq!(preview("a\r\nb\r\nc\r\n"), vec!["a", "b", "c"]);
        assert_eq!(preview("1\n2\n3\n4\n5\n"), vec!["1", "2", "3", "+2 more lines"]);
    }
}
