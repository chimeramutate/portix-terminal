//! PTY session: spawns a child on a PTY, drives a `Term`, and kills the whole
//! process group on drop. Signals go through `rustix::process`, so no `unsafe`.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use rustix::process::{kill_process_group, test_kill_process, Pid, Signal};

use crate::event::{Event, EventListener, Notify, WindowSize};
use crate::event_loop::{EventLoop, Msg, Notifier};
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

/// Event listener that answers fixed-format queries and forwards every event.
///
/// It already writes `PtyWrite`/size/color replies to the PTY, so UI code must
/// not write `PtyWrite` events again.
#[derive(Clone)]
pub struct Proxy {
    notifier: Arc<OnceLock<Notifier>>,
    exited: Arc<AtomicBool>,
    size: Arc<Mutex<WindowSize>>,
    tx: Sender<Event>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::ChildExit(_)) {
            self.exited.store(true, Ordering::SeqCst);
        }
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
    exited: Arc<AtomicBool>,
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
        let exited = Arc::new(AtomicBool::new(false));
        let proxy = Proxy { notifier: slot.clone(), exited: exited.clone(), size: size.clone(), tx };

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
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let notifier = Notifier(event_loop.channel());
        let _ = slot.set(Notifier(event_loop.channel()));
        // The loop can end without a ChildExit (Exited(None), poll/read error).
        // The returned EventLoop owns the Pty, whose drop reaps the child, so
        // mark exited only after that drop: from then on the pgid may be reused.
        let loop_thread = event_loop.spawn();
        let done = exited.clone();
        thread::spawn(move || {
            drop(loop_thread.join());
            done.store(true, Ordering::SeqCst);
        });

        Ok((Session { term, notifier, size, exited, pid }, rx))
    }

    pub fn term(&self) -> &Arc<FairMutex<Term<Proxy>>> {
        &self.term
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// True once the child has exited (its pid may be reused after that).
    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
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
        let _ = self.notifier.0.send(Msg::Shutdown);
        // Child already reaped: its pid/group may belong to someone else now.
        let Some(pid) = Pid::from_raw(self.pid as i32) else { return };
        if self.exited() {
            return;
        }
        // The child called setsid, so its pid is also its process group id.
        let _ = kill_process_group(pid, Signal::HUP);
        // Upstream Pty::drop blocks in wait(); a SIGHUP-ignoring child must still die.
        let exited = self.exited.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(2));
            if exited.load(Ordering::SeqCst) {
                return;
            }
            if test_kill_process(pid).is_ok() {
                let _ = kill_process_group(pid, Signal::KILL);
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
        let pid = s.pid();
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
        let pid = s.pid();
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
        let pid = s.pid();
        let _ = s.notifier.0.send(Msg::Shutdown);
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
}
