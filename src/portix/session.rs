//! PTY session: spawns a child on a PTY, drives a `Term`, and kills the whole
//! process group on drop. This is the only file in the crate's Portix code
//! that uses `unsafe`.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use crate::event::{Event, EventListener, Notify, WindowSize};
use crate::event_loop::{EventLoop, EventLoopSender, Msg};
use crate::portix::reply::{config, reply_for};
use crate::sync::FairMutex;
use crate::term::Term;
use crate::term::test::TermSize;
use crate::term::{MIN_COLUMNS, MIN_SCREEN_LINES};
use crate::tty::{self, Options, Shell};

pub const MAX_COLS: usize = 1000;
pub const MAX_LINES: usize = 500;

pub fn clamp_size(cols: usize, lines: usize) -> TermSize {
    TermSize::new(cols.clamp(MIN_COLUMNS, MAX_COLS), lines.clamp(MIN_SCREEN_LINES, MAX_LINES))
}

#[derive(Clone)]
struct Notifier(EventLoopSender);

impl Notify for Notifier {
    fn notify<B: Into<std::borrow::Cow<'static, [u8]>>>(&self, bytes: B) {
        let _ = self.0.send(Msg::Input(bytes.into()));
    }
}

/// Event listener that answers fixed-format queries and forwards every event.
#[derive(Clone)]
pub struct Proxy {
    notifier: Arc<OnceLock<Notifier>>,
    size: Arc<Mutex<WindowSize>>,
    tx: Sender<Event>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let size = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(reply), Some(n)) = (reply_for(&event, size), self.notifier.get()) {
            n.notify(reply.into_bytes());
        }
        let _ = self.tx.send(event);
    }
}

pub struct Session {
    term: Arc<FairMutex<Term<Proxy>>>,
    notifier: Notifier,
    size: Arc<Mutex<WindowSize>>,
    pid: u32,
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
        let proxy = Proxy { notifier: slot.clone(), size: size.clone(), tx };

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
        let pid = pty.child().id();

        let term = Arc::new(FairMutex::new(Term::new(config(), &dims, proxy.clone())));
        let event_loop = EventLoop::new(term.clone(), proxy, pty, false, false)?;
        let notifier = Notifier(event_loop.channel());
        let _ = slot.set(notifier.clone());
        event_loop.spawn();

        Ok((Session { term, notifier, size, pid }, rx))
    }

    pub fn term(&self) -> &Arc<FairMutex<Term<Proxy>>> {
        &self.term
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn write(&self, bytes: Vec<u8>) {
        self.notifier.notify(bytes);
    }

    pub fn resize(&self, cols: usize, lines: usize, cell_w: u16, cell_h: u16) {
        let dims = clamp_size(cols, lines);
        let ws = window_size(dims.columns, dims.screen_lines, cell_w, cell_h);
        *self.size.lock().unwrap_or_else(|e| e.into_inner()) = ws;
        let _ = self.notifier.0.send(Msg::Resize(ws));
        self.term.lock().resize(dims);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let pid = self.pid as i32;
        let _ = self.notifier.0.send(Msg::Shutdown);
        // SAFETY: plain signal to our own child's process group (child called setsid).
        unsafe { libc::kill(-pid, libc::SIGHUP) };
        // Upstream Pty::drop blocks in wait(); a SIGHUP-ignoring child must still die.
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(2));
            // SAFETY: signal 0 only probes for existence.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            if alive {
                // SAFETY: SIGKILL to the child's process group.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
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

    fn gone(pid: u32) -> bool {
        // SAFETY: signal 0 only probes for existence.
        unsafe { libc::kill(pid as i32, 0) != 0 }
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
        let pid = s.pid();
        drop(s);
        assert!(wait_gone(pid, 3), "child {pid} survived drop");
        // SAFETY: cleanup of our own test child on failure.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    }

    #[test]
    fn sigterm_ignoring_child_is_killed() {
        let (s, _rx) =
            Session::spawn("/bin/sh", &["-c".into(), "trap \"\" HUP; sleep 100".into()], 80, 24)
                .unwrap();
        let pid = s.pid();
        thread::sleep(Duration::from_millis(300));
        drop(s);
        let ok = wait_gone(pid, 4);
        // SAFETY: cleanup of our own test child on failure.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        assert!(ok, "child {pid} ignoring HUP survived drop");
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
}
