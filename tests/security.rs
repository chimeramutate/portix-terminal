use std::cell::RefCell;
use std::rc::Rc;

use portix_terminal::grid::Dimensions;
use portix_terminal::event::{Event, EventListener, WindowSize};
use portix_terminal::portix::theme::Theme;
use portix_terminal::portix::reply::{config, reply_for, SCROLLBACK};
use portix_terminal::term::test::TermSize;
use portix_terminal::term::{Config, MIN_COLUMNS, Osc52, Term};
use portix_terminal::vte::ansi::{Processor, StdSyncHandler};

pub struct Recorder(pub Rc<RefCell<Vec<Event>>>);

impl EventListener for Recorder {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

pub fn term_with_config(
    config: Config,
    cols: usize,
    lines: usize,
) -> (Term<Recorder>, Rc<RefCell<Vec<Event>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let term = Term::new(config, &TermSize::new(cols, lines), Recorder(events.clone()));
    (term, events)
}

pub fn term_with_recorder(cols: usize, lines: usize) -> (Term<Recorder>, Rc<RefCell<Vec<Event>>>) {
    term_with_config(Config::default(), cols, lines)
}

pub fn feed(term: &mut Term<Recorder>, bytes: &[u8]) {
    Processor::<StdSyncHandler>::new().advance(term, bytes);
}

#[test]
fn osc52_is_ignored_by_default() {
    let (mut term, events) = term_with_recorder(80, 24);
    feed(&mut term, b"\x1b]52;c;?\x07\x1b]52;c;aGk=\x07");
    assert!(!events
        .borrow()
        .iter()
        .any(|e| matches!(e, Event::ClipboardLoad(..) | Event::ClipboardStore(..))));
}

const SIZE: WindowSize = WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };

#[test]
fn osc52_positive_control() {
    let config = Config { osc52: Osc52::CopyPaste, ..Default::default() };
    let (mut term, events) = term_with_config(config, 80, 24);
    feed(&mut term, b"\x1b]52;c;?\x07\x1b]52;c;aGk=\x07");
    let ev = events.borrow();
    assert!(ev.iter().any(|e| matches!(e, Event::ClipboardLoad(..))));
    assert!(ev.iter().any(|e| matches!(e, Event::ClipboardStore(..))));
}

#[test]
fn title_is_never_echoed() {
    for kind in KINDS {
        let (written, _) = through_session(kind, b"\x1b]2;$(rm -rf ~)\x07\x1b[21t\x1b[20tok");
        assert!(written.is_empty(), "{kind:?} wrote {written:?}");
    }
}

#[test]
fn device_attributes_still_answered() {
    for kind in KINDS {
        let (written, _) = through_session(kind, b"\x1b[cok");
        let ok = written.starts_with(b"\x1b[?") && written.ends_with(b"c");
        assert!(ok, "{kind:?} wrote {written:?}");
        assert_eq!(written.iter().filter(|&&b| b == 0x1b).count(), 1, "{kind:?}");
    }
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Pty,
    Stream,
}

const KINDS: [Kind; 2] = [Kind::Pty, Kind::Stream];

/// Feeds `bytes` (which must end with `ok`) to a session of `kind` and returns
/// the bytes it wrote back (replies) plus its events. PTY: a raw-mode child
/// `cat`s the bytes to the terminal, then copies what the session writes to a file.
fn through_session(kind: Kind, bytes: &[u8]) -> (Vec<u8>, Vec<Event>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use portix_terminal::index::{Column, Line};
    use portix_terminal::portix::session::{Session, StreamSink};

    static N: AtomicUsize = AtomicUsize::new(0);
    let tag = format!("portix-sec-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
    let dir = std::env::temp_dir();
    let (inp, out) = (dir.join(format!("{tag}.in")), dir.join(format!("{tag}.out")));
    let (w_tx, w_rx) = mpsc::channel();
    let (session, rx, _input) = match kind {
        Kind::Pty => {
            std::fs::write(&inp, bytes).unwrap();
            let script = r#"stty raw -echo; cat "$0"; cat > "$1""#;
            let args =
                ["-c", script, inp.to_str().unwrap(), out.to_str().unwrap()].map(String::from);
            let (s, rx) = Session::spawn("/bin/sh", &args, 80, 24).unwrap();
            (s, rx, None)
        },
        Kind::Stream => {
            let (in_tx, in_rx) = mpsc::channel();
            let sink = StreamSink {
                write: Box::new(move |b| {
                    let _ = w_tx.send(b);
                }),
                resize: Box::new(|_, _| {}),
            };
            let (s, rx) = Session::stream(80, 24, in_rx, sink);
            for c in bytes.chunks(64 * 1024) {
                in_tx.send(c.to_vec()).unwrap();
            }
            (s, rx, Some(in_tx))
        },
    };
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let row: String = {
            let t = session.term().lock();
            (0..2).map(|c| t.grid()[Line(0)][Column(c)].c).collect()
        };
        if row == "ok" {
            break;
        }
        assert!(Instant::now() < end, "{kind:?}: row0={row:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Replies are written before `ok` is parsed; give the PTY child time to copy them.
    std::thread::sleep(Duration::from_millis(300));
    let written = match kind {
        Kind::Pty => std::fs::read(&out).unwrap_or_default(),
        Kind::Stream => w_rx.try_iter().flatten().collect(),
    };
    drop(session);
    let _ = std::fs::remove_file(&inp);
    let _ = std::fs::remove_file(&out);
    (written, rx.try_iter().collect())
}

#[test]
fn window_ops_do_not_resize() {
    let (mut term, _) = term_with_recorder(80, 24);
    feed(&mut term, b"\x1b[8;9999;9999t");
    assert!(term.columns() == 80 && term.screen_lines() == 24);
}

#[test]
fn hyperlinks_never_emit_events() {
    let (mut term, events) = term_with_recorder(80, 24);
    feed(&mut term, b"\x1b]8;;file:///etc/passwd\x07 x \x1b]8;;\x07");
    for e in events.borrow().iter() {
        if !matches!(e, Event::Wakeup | Event::MouseCursorDirty) {
            assert!(reply_for(e, SIZE, &Theme::default()).is_none(), "{e:?}");
        }
    }
}

#[test]
fn scrollback_is_capped() {
    let (mut term, _) = term_with_config(config(), 80, 24);
    let mut p = Processor::<StdSyncHandler>::new();
    for _ in 0..20_000 {
        p.advance(&mut term, b"x\r\n");
    }
    assert_eq!(term.grid().history_size(), SCROLLBACK);
}

#[test]
fn random_bytes_never_panic() {
    let mut x: u64 = 0x9E3779B97F4A7C15;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let (mut term, _) = term_with_recorder(80, 24);
    let mut p = Processor::<StdSyncHandler>::new();
    for i in 1..=10_000 {
        let len = 1 + next() as usize % 512;
        let buf: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        p.advance(&mut term, &buf);
        if i % 100 == 0 {
            let (c, l) = (1 + next() as usize % 200, 1 + next() as usize % 100);
            term.resize(TermSize::new(c, l));
            assert_eq!((term.columns(), term.screen_lines()), (c.max(MIN_COLUMNS), l));
        }
    }
}

#[test]
fn resize_to_one_column_with_wide_char_terminates() {
    let (mut term, _) = term_with_recorder(80, 24);
    for _ in 0..5 {
        feed(&mut term, "漢字漢字\r\n".as_bytes());
    }
    term.resize(TermSize::new(1, 24));
    assert_eq!(term.columns(), MIN_COLUMNS);
    term.resize(TermSize::new(80, 24));
}

#[test]
fn new_with_one_column_and_wide_char_does_not_panic() {
    let (mut term, _) = term_with_recorder(1, 24);
    assert_eq!(term.columns(), MIN_COLUMNS);
    feed(&mut term, "漢".as_bytes());
}

#[test]
fn unterminated_osc_is_capped() {
    use portix_terminal::index::{Column, Line};
    use portix_terminal::portix::osc_cap::{MAX_OSC, OscCap};

    let (mut term, _) = term_with_recorder(80, 24);
    let mut parser = Processor::<StdSyncHandler>::new();
    let mut cap = OscCap::default();
    let mut through = 0;
    let mut chunk = vec![b'a'; 64 * 1024];
    chunk[..4].copy_from_slice(b"\x1b]0;");
    for i in 0..1024 {
        let mut buf = chunk.clone();
        if i > 0 {
            buf[..4].fill(b'a');
        }
        let n = cap.filter(&mut buf);
        through += n;
        parser.advance(&mut term, &buf[..n]);
    }
    // 64 MiB in, only the OSC introducer plus MAX_OSC payload bytes reach vte.
    assert!(through <= MAX_OSC + 8, "{through} bytes passed the cap");
    let mut tail = b"\x07hi".to_vec();
    let n = cap.filter(&mut tail);
    parser.advance(&mut term, &tail[..n]);
    let row: String = (0..2).map(|c| term.grid()[Line(0)][Column(c)].c).collect();
    assert_eq!(row, "hi");
}

#[test]
fn unterminated_osc_is_capped_in_sessions() {
    use portix_terminal::portix::osc_cap::MAX_OSC;

    let mut bytes = b"\x1b]2;".to_vec();
    bytes.resize(1 << 20, b'a');
    bytes.extend(b"\x07ok");
    for kind in KINDS {
        let (_, events) = through_session(kind, &bytes);
        let title = events.iter().find_map(|e| match e {
            Event::Title(t) => Some(t.len()),
            _ => None,
        });
        let len = title.unwrap_or_else(|| panic!("{kind:?}: no title event"));
        assert!(len <= MAX_OSC, "{kind:?}: title of {len} bytes passed the cap");
    }
}
