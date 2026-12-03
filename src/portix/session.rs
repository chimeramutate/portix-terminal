//! Terminal session. `Session::spawn` runs a child on a PTY and kills its whole
//! process group on drop (signals go through `rustix::process`, so no `unsafe`).
//! `Session::stream` drives a `Term` from a byte stream (e.g. a remote channel),
//! sending keystrokes and replies to a `StreamSink`.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

#[cfg(unix)]
use rustix::process::{kill_process_group, test_kill_process, Pid, Signal};

use crate::event::{Event, EventListener, Notify, WindowSize};
use crate::event_loop::{EventLoop, Msg, Notifier};
use crate::portix::osc_cap::OscCap;
use crate::portix::reply::{config, reply_for};
use crate::portix::theme::Theme;
use crate::sync::FairMutex;
use crate::term::Term;
use crate::term::test::TermSize;
use crate::term::{MIN_COLUMNS, MIN_SCREEN_LINES};
use crate::tty::{self, Options, Shell};
use crate::vte::ansi::{Processor, StdSyncHandler};

pub const MAX_COLS: usize = 1000;
pub const MAX_LINES: usize = 500;

pub fn clamp_size(cols: usize, lines: usize) -> TermSize {
    TermSize::new(cols.clamp(MIN_COLUMNS, MAX_COLS), lines.clamp(MIN_SCREEN_LINES, MAX_LINES))
}

/// Byte-stream session output. Neither callback may block: `write` runs on the
/// parser thread with the `Term` locked (replies) and on the caller's thread
/// (keystrokes); `resize` runs on the caller's thread, unlocked.
pub struct StreamSink {
    /// Keystrokes and filtered replies.
    pub write: Box<dyn Fn(Vec<u8>) + Send + Sync>,
    /// `(cols, lines)` after clamping.
    pub resize: Box<dyn Fn(u16, u16) + Send + Sync>,
}

/// Where keystrokes and replies go.
enum Writer {
    Pty(Notifier),
    /// `None` once the `Session` is dropped, so the sink closures are released
    /// even while the parser thread still waits on `input`.
    Stream(Mutex<Option<StreamSink>>),
}

fn sink(m: &Mutex<Option<StreamSink>>) -> std::sync::MutexGuard<'_, Option<StreamSink>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Writer {
    fn write(&self, bytes: Vec<u8>) {
        match self {
            Writer::Pty(n) => n.notify(bytes),
            Writer::Stream(_) if bytes.is_empty() => {},
            Writer::Stream(m) => {
                if let Some(s) = sink(m).as_ref() {
                    (s.write)(bytes);
                }
            },
        }
    }
}

/// Event listener that answers fixed-format queries and forwards every event.
///
/// It already writes `PtyWrite`/size/color replies to the session's writer, so
/// UI code must not write `PtyWrite` events again.
#[derive(Clone)]
pub struct Proxy {
    writer: Arc<OnceLock<Writer>>,
    exited: Arc<AtomicBool>,
    size: Arc<Mutex<WindowSize>>,
    theme: Arc<Mutex<Theme>>,
    tx: Sender<Event>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::ChildExit(_)) {
            self.exited.store(true, Ordering::SeqCst);
        }
        let size = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        let theme = *self.theme.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(reply), Some(w)) = (reply_for(&event, size, &theme), self.writer.get()) {
            w.write(reply.into_bytes());
        }
        let _ = self.tx.send(event);
    }
}

pub struct Session {
    term: Arc<FairMutex<Term<Proxy>>>,
    writer: Arc<OnceLock<Writer>>,
    size: Arc<Mutex<WindowSize>>,
    exited: Arc<AtomicBool>,
    theme: Arc<Mutex<Theme>>,
    /// PTY child; `None` for stream sessions.
    pid: Option<u32>,
}

fn window_size(cols: usize, lines: usize, cell_w: u16, cell_h: u16) -> WindowSize {
    WindowSize { num_lines: lines as u16, num_cols: cols as u16, cell_width: cell_w, cell_height: cell_h }
}

impl Session {
    pub fn spawn(
        program: &str,
        args: &[String],
        cols: usize,
        lines: usize,
    ) -> io::Result<(Session, Receiver<Event>)> {
        let dims = clamp_size(cols, lines);
        let ws = window_size(dims.columns, dims.screen_lines, 1, 1);
        let size = Arc::new(Mutex::new(ws));
        let (tx, rx) = mpsc::channel();
        let slot = Arc::new(OnceLock::new());
        let exited = Arc::new(AtomicBool::new(false));
        let theme = Arc::new(Mutex::new(Theme::default()));
        let proxy = Proxy { writer: slot.clone(), exited: exited.clone(), size: size.clone(), theme: theme.clone(), tx };

        let env = HashMap::from([
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("COLORTERM".to_string(), "truecolor".to_string()),
        ]);
        let opts = Options {
            shell: Some(Shell::new(program.to_string(), args.to_vec())),
            env,
            ..Default::default()
        };
        let pty = tty::new(&opts, ws, 0)?;
        #[cfg(unix)]
        let pid = Some(pty.child().id());
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map(|p| p.get());

        let term = Arc::new(FairMutex::new(Term::new(config(), &dims, proxy.clone())));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let _ = slot.set(Writer::Pty(Notifier(event_loop.channel())));
        // The loop can end without a ChildExit (Exited(None), poll/read error).
        // The returned EventLoop owns the Pty, whose drop reaps the child, so
        // mark exited only after that drop: from then on the pgid may be reused.
        let loop_thread = event_loop.spawn();
        let done = exited.clone();
        thread::spawn(move || {
            drop(loop_thread.join());
            done.store(true, Ordering::SeqCst);
        });

        Ok((Session { term, writer: slot, size, exited, theme, pid }, rx))
    }

    /// Drives a `Term` from `input` chunks. Keystrokes and replies go to
    /// `sink.write`. When `input` disconnects the session counts as exited and
    /// a `ChildExit` (status success) is sent, as on the PTY path.
    ///
    /// Dropping the `Session` drops `sink` (its closures and whatever they
    /// capture) at once. The parser thread, and the `Term` it shares, end when
    /// the `input` sender is dropped.
    pub fn stream(
        cols: usize,
        lines: usize,
        input: Receiver<Vec<u8>>,
        sink: StreamSink,
    ) -> (Session, Receiver<Event>) {
        let dims = clamp_size(cols, lines);
        let size = Arc::new(Mutex::new(window_size(dims.columns, dims.screen_lines, 1, 1)));
        let (tx, rx) = mpsc::channel();
        let writer = Arc::new(OnceLock::from(Writer::Stream(Mutex::new(Some(sink)))));
        let exited = Arc::new(AtomicBool::new(false));
        let theme = Arc::new(Mutex::new(Theme::default()));
        let proxy = Proxy { writer: writer.clone(), exited: exited.clone(), size: size.clone(), theme: theme.clone(), tx };
        let term = Arc::new(FairMutex::new(Term::new(config(), &dims, proxy.clone())));

        let t = term.clone();
        let done = exited.clone();
        thread::spawn(move || {
            // Same OSC cap and parser path as `EventLoop::pty_read`.
            let mut cap = OscCap::default();
            let mut parser = Processor::<StdSyncHandler>::new();
            loop {
                let chunk = match parser.sync_timeout().sync_timeout() {
                    None => input.recv().map_err(|_| true),
                    Some(at) => input
                        .recv_timeout(at.saturating_duration_since(Instant::now()))
                        .map_err(|e| e == mpsc::RecvTimeoutError::Disconnected),
                };
                let mut chunk = match chunk {
                    Ok(c) => c,
                    Err(true) => break,
                    // Synchronized update timed out.
                    Err(false) => {
                        parser.stop_sync(&mut *t.lock());
                        proxy.send_event(Event::Wakeup);
                        continue;
                    },
                };
                let kept = cap.filter(&mut chunk);
                parser.advance(&mut *t.lock(), &chunk[..kept]);
                if kept > 0 && parser.sync_bytes_count() < kept {
                    proxy.send_event(Event::Wakeup);
                }
            }
            t.lock().exit();
            done.store(true, Ordering::SeqCst);
            proxy.send_event(Event::ChildExit(Default::default()));
            proxy.send_event(Event::Wakeup);
        });

        (Session { term, writer, size, exited, theme, pid: None }, rx)
    }

    pub fn term(&self) -> &Arc<FairMutex<Term<Proxy>>> {
        &self.term
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// True once the child has exited (its pid may be reused after that), or
    /// a stream session's input has closed.
    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// Colors reported to programs that ask (OSC 4/10/11).
    pub fn set_theme(&self, theme: Theme) {
        *self.theme.lock().unwrap_or_else(|e| e.into_inner()) = theme;
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if let Some(w) = self.writer.get() {
            w.write(bytes);
        }
    }

    pub fn resize(&self, cols: usize, lines: usize, cell_w: u16, cell_h: u16) {
        let dims = clamp_size(cols, lines);
        let ws = window_size(dims.columns, dims.screen_lines, cell_w, cell_h);
        *self.size.lock().unwrap_or_else(|e| e.into_inner()) = ws;
        match self.writer.get() {
            Some(Writer::Pty(n)) => drop(n.0.send(Msg::Resize(ws))),
            Some(Writer::Stream(m)) => {
                if let Some(s) = sink(m).as_ref() {
                    (s.resize)(ws.num_cols, ws.num_lines);
                }
            },
            None => {},
        }
        self.term.lock().resize(dims);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Stream sessions own no process: release the sink, and the parser
        // thread ends when input closes.
        if let Some(Writer::Stream(m)) = self.writer.get() {
            drop(sink(m).take());
            return;
        }
        let Some(Writer::Pty(n)) = self.writer.get() else { return };
        let _ = n.0.send(Msg::Shutdown);
        // Windows: the event loop drops the ConPTY, and closing it ends the shell.
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            self.kill_group(pid);
        }
    }
}

impl Session {
    #[cfg(unix)]
    fn kill_group(&self, pid: u32) {
        // Child already reaped: its pid/group may belong to someone else now.
        let Some(pid) = Pid::from_raw(pid as i32) else { return };
        if self.exited() {
            return;
        }
        // The child called setsid, so its pid is also its process group id.
        let _ = kill_process_group(pid, Signal::HUP);
        // Upstream Pty::drop blocks in wait(); a SIGHUP-ignoring child must still die.
        let exited = self.exited.clone();
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_secs(2));
            if exited.load(Ordering::SeqCst) {
                return;
            }
            if test_kill_process(pid).is_ok() {
                let _ = kill_process_group(pid, Signal::KILL);
            }
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::grid::Dimensions;
    use crate::index::{Column, Line};

    fn sh(script: &str) -> (Session, Receiver<Event>) {
        Session::spawn("/bin/sh", &["-c".into(), script.into()], 80, 24).unwrap()
    }

    fn wait_exit(rx: &Receiver<Event>) -> std::process::ExitStatus {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left).expect("no ChildExit within 5s") {
                Event::ChildExit(s) => return s,
                _ => {},
            }
        }
    }

    fn pid_of(pid: u32) -> Pid {
        Pid::from_raw(pid as i32).unwrap()
    }

    fn gone(pid: u32) -> bool {
        test_kill_process(pid_of(pid)).is_err()
    }

    fn wait_gone(pid: u32, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if gone(pid) {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn spawns_and_renders() {
        let (s, rx) = sh("printf hi");
        wait_exit(&rx);
        let term = s.term().lock();
        let row: String = (0..2).map(|c| term.grid()[Line(0)][Column(c)].c).collect();
        assert_eq!(row, "hi");
    }

    #[test]
    fn child_exit_is_reported() {
        let (_s, rx) = sh("exit 3");
        assert_eq!(wait_exit(&rx).code(), Some(3));
    }

    #[test]
    fn drop_kills_process_group() {
        let (s, _rx) = Session::spawn("/bin/sleep", &["100".into()], 80, 24).unwrap();
        let pid = s.pid().unwrap();
        drop(s);
        assert!(wait_gone(pid, 3), "child {pid} survived drop");
        // Cleanup of our own test child on failure.
        let _ = kill_process_group(pid_of(pid), Signal::KILL);
    }

    #[test]
    fn sigterm_ignoring_child_is_killed() {
        let (s, _rx) =
            Session::spawn("/bin/sh", &["-c".into(), "trap \"\" HUP; sleep 100".into()], 80, 24)
                .unwrap();
        let pid = s.pid().unwrap();
        thread::sleep(Duration::from_millis(300));
        drop(s);
        let ok = wait_gone(pid, 4);
        // Cleanup of our own test child on failure.
        let _ = kill_process_group(pid_of(pid), Signal::KILL);
        assert!(ok, "child {pid} ignoring HUP survived drop");
    }

    #[test]
    fn empty_write_is_harmless() {
        let (s, _rx) = Session::spawn("/bin/cat", &[], 80, 24).unwrap();
        s.write(Vec::new());
        s.write(b"hi\r".to_vec());
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let row: String = {
                let t = s.term().lock();
                (0..2).map(|c| t.grid()[Line(0)][Column(c)].c).collect()
            };
            if row == "hi" {
                break;
            }
            assert!(Instant::now() < end, "no echo, row0={row:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn no_signal_after_child_exit() {
        let (s, rx) = sh("exit 0");
        wait_exit(&rx);
        assert!(s.exited());
        drop(s);
    }

    #[test]
    fn loop_end_marks_exited_without_child_exit() {
        // Shutdown ends the loop with no ChildExit; the flag must still flip.
        let (s, _rx) = Session::spawn("/bin/sleep", &["100".into()], 80, 24).unwrap();
        let pid = s.pid().unwrap();
        let Some(Writer::Pty(n)) = s.writer.get() else { unreachable!() };
        let _ = n.0.send(Msg::Shutdown);
        // Pty::drop sends SIGHUP and reaps, so sleep dies and the flag is set.
        let end = Instant::now() + Duration::from_secs(5);
        while !s.exited() {
            assert!(Instant::now() < end, "exited not set after loop end");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(gone(pid));
    }

    #[test]
    fn clamp_size_bounds() {
        let a = clamp_size(0, 0);
        assert_eq!((a.columns, a.screen_lines), (MIN_COLUMNS, MIN_SCREEN_LINES));
        let b = clamp_size(100000, 100000);
        assert_eq!((b.columns, b.screen_lines), (1000, 500));
        let c = clamp_size(80, 24);
        assert_eq!((c.columns, c.screen_lines), (80, 24));
    }

    #[test]
    fn size_report_uses_view_size() {
        let (s, rx) = sh("sleep 0.3; printf '\\033[18t'; sleep 1");
        s.resize(100, 30, 8, 16);
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left).expect("no size reply within 5s") {
                Event::PtyWrite(t) => {
                    assert_eq!(t, "\x1b[8;30;100t");
                    break;
                },
                _ => {},
            }
        }
    }

    type Sunk = (Receiver<Vec<u8>>, Receiver<(u16, u16)>);

    fn stream() -> (Session, Receiver<Event>, Sender<Vec<u8>>, Sunk) {
        let (in_tx, in_rx) = mpsc::channel();
        let (w_tx, w_rx) = mpsc::channel();
        let (r_tx, r_rx) = mpsc::channel();
        let sink = StreamSink {
            write: Box::new(move |b| {
                let _ = w_tx.send(b);
            }),
            resize: Box::new(move |c, l| {
                let _ = r_tx.send((c, l));
            }),
        };
        let (s, rx) = Session::stream(80, 24, in_rx, sink);
        (s, rx, in_tx, (w_rx, r_rx))
    }

    fn row0(s: &Session, n: usize) -> String {
        let t = s.term().lock();
        (0..n).map(|c| t.grid()[Line(0)][Column(c)].c).collect()
    }

    fn wait_row0(s: &Session, want: &str, secs: u64) {
        let end = Instant::now() + Duration::from_secs(secs);
        while row0(s, want.len()) != want {
            assert!(Instant::now() < end, "row0={:?}", row0(s, want.len()));
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn stream_session_renders_input() {
        let (s, _rx, input, _sink) = stream();
        input.send(b"hi".to_vec()).unwrap();
        wait_row0(&s, "hi", 1);
        assert_eq!(s.pid(), None);
    }

    #[test]
    fn stream_session_answers_da_through_sink() {
        // What the PTY path produces for the same query.
        let (_p, prx) = sh("printf '\\033[c'; sleep 1");
        let pty_reply = loop {
            match prx.recv_timeout(Duration::from_secs(5)).expect("no PTY DA reply") {
                e @ Event::PtyWrite(_) => break reply_for(&e, window_size(80, 24, 1, 1), &Theme::default()).unwrap(),
                _ => {},
            }
        };
        let (_s, _rx, input, (w, _)) = stream();
        input.send(b"\x1b[c".to_vec()).unwrap();
        let got = w.recv_timeout(Duration::from_secs(1)).expect("no DA reply on sink");
        assert_eq!(got, pty_reply.into_bytes());
        assert!(got.starts_with(b"\x1b[?"));
    }

    #[test]
    fn stream_session_does_not_echo_title() {
        let (_s, _rx, input, (w, _)) = stream();
        input.send(b"\x1b]2;$(rm -rf ~)\x07\x1b[21t".to_vec()).unwrap();
        assert!(w.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn stream_session_clamps_resize() {
        let (s, _rx, _input, (_, r)) = stream();
        s.resize(100000, 100000, 1, 1);
        assert_eq!(r.recv_timeout(Duration::from_secs(1)).unwrap(), (MAX_COLS as u16, MAX_LINES as u16));
        let t = s.term().lock();
        assert_eq!((t.columns(), t.screen_lines()), (MAX_COLS, MAX_LINES));
    }

    #[test]
    fn stream_session_exits_when_input_closes() {
        let (s, rx, input, _sink) = stream();
        assert!(!s.exited());
        drop(input);
        let end = Instant::now() + Duration::from_secs(1);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if let Event::ChildExit(_) = rx.recv_timeout(left).expect("no exit event within 1s") {
                break;
            }
        }
        assert!(s.exited());
    }

    #[test]
    fn stream_session_caps_osc() {
        use crate::portix::osc_cap::MAX_OSC;
        // A 1 MB OSC title, split across chunks; the BEL ends it so `ok` renders.
        let (s, rx, input, _sink) = stream();
        input.send(b"\x1b]2;".to_vec()).unwrap();
        for _ in 0..16 {
            input.send(vec![b'a'; 64 * 1024]).unwrap();
        }
        input.send(b"\x07ok".to_vec()).unwrap();
        wait_row0(&s, "ok", 5);
        let title = rx.try_iter().find_map(|e| match e {
            Event::Title(t) => Some(t),
            _ => None,
        });
        let title = title.expect("no title event");
        assert!(title.len() <= MAX_OSC, "title of {} bytes passed the cap", title.len());
    }

    #[test]
    fn stream_session_drop_releases_sink() {
        let held = Arc::new(());
        let (w, r) = (held.clone(), held.clone());
        let sink = StreamSink {
            write: Box::new(move |_| {
                let _ = &w;
            }),
            resize: Box::new(move |_, _| {
                let _ = &r;
            }),
        };
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>();
        let (s, _rx) = Session::stream(80, 24, in_rx, sink);
        in_tx.send(b"\x1b[c".to_vec()).unwrap();
        assert_eq!(Arc::strong_count(&held), 3);
        drop(s);
        // Input is still open, yet the sink closures are gone.
        assert_eq!(Arc::strong_count(&held), 1);
        in_tx.send(b"\x1b[c".to_vec()).unwrap();
        drop(in_tx);
    }
}
