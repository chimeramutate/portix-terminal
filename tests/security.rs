use std::cell::RefCell;
use std::rc::Rc;

use portix_terminal::event::{Event, EventListener};
use portix_terminal::term::test::TermSize;
use portix_terminal::term::{Config, Term};
use portix_terminal::vte::ansi::{Processor, StdSyncHandler};

pub struct Recorder(pub Rc<RefCell<Vec<Event>>>);

impl EventListener for Recorder {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

pub fn term_with_recorder(cols: usize, lines: usize) -> (Term<Recorder>, Rc<RefCell<Vec<Event>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let term = Term::new(Config::default(), &TermSize::new(cols, lines), Recorder(events.clone()));
    (term, events)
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
