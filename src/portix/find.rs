//! Pure find-in-terminal logic: literal, case-insensitive matches over
//! scrollback and screen, plus the font-size clamp used by zoom.

use crate::grid::Dimensions;
use crate::index::{Column, Direction, Point};
use crate::term::Term;
use crate::term::search::{Match, RegexIter, RegexSearch};

pub const MIN_FONT: f32 = 8.0;
pub const MAX_FONT: f32 = 48.0;

/// Position in the match list: `current` is 1-based, 0 when there are none.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct FindStatus {
    pub current: usize,
    pub total: usize,
}

pub fn clamp_font(size: f32) -> f32 {
    size.clamp(MIN_FONT, MAX_FONT)
}

/// Backslash-escapes regex metacharacters (the regex-syntax set).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Every match of `query` as literal text, oldest (top of history) first.
/// A blank query has no matches.
pub fn matches<T>(term: &Term<T>, query: &str) -> Vec<Match> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    // `(?i)` overrides RegexSearch's smart case (uppercase query = case-sensitive).
    let Ok(mut regex) = RegexSearch::new(&format!("(?i){}", escape(query))) else {
        return Vec::new();
    };
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    RegexIter::new(start, end, Direction::Right, term, &mut regex).collect()
}

/// Index after moving one match toward newer output (`forward`) or older, wrapping.
pub fn step(i: usize, total: usize, forward: bool) -> usize {
    if total == 0 {
        0
    } else if forward {
        (i + 1) % total
    } else {
        (i + total - 1) % total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::VoidListener;
    use crate::portix::reply::config;
    use crate::term::test::TermSize;
    use crate::vte::ansi::{Processor, StdSyncHandler};

    fn term(text: &str) -> Term<VoidListener> {
        let mut t = Term::new(config(), &TermSize::new(80, 24), VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut t, text.as_bytes());
        t
    }

    #[test]
    fn empty_query_has_no_matches() {
        let t = term("hello  world");
        assert_eq!(matches(&t, "").len(), 0);
        assert_eq!(matches(&t, "  ").len(), 0);
    }

    #[test]
    fn query_is_literal() {
        let t = term("a.b axb (x");
        assert_eq!(matches(&t, "a.b").len(), 1);
        assert_eq!(matches(&t, "(").len(), 1);
    }

    #[test]
    fn escapes_every_metacharacter() {
        let s = r"\.+*?()|[]{}^$#&-~";
        let t = term(s);
        assert_eq!(matches(&t, s).len(), 1);
    }

    #[test]
    fn case_insensitive() {
        let t = term("Error error ERROR");
        assert_eq!(matches(&t, "error").len(), 3);
        assert_eq!(matches(&t, "ERROR").len(), 3);
    }

    #[test]
    fn finds_matches_in_history() {
        let lines: Vec<String> = (0..200).map(|n| format!("line {n}")).collect();
        let t = term(&lines.join("\r\n"));
        assert!(t.grid().history_size() > 0);
        let want = lines.iter().filter(|l| l.contains("line 3")).count();
        assert_eq!(matches(&t, "line 3").len(), want);
    }

    #[test]
    fn next_prev_wrap() {
        let t = term("x x x");
        let n = matches(&t, "x").len();
        assert_eq!(n, 3);
        let newest = n - 1;
        let next = step(newest, n, true);
        assert_eq!(next + 1, 1);
        assert_eq!(step(next, n, false) + 1, 3);
    }

    #[test]
    fn font_size_clamps() {
        assert_eq!(clamp_font(4.0), 8.0);
        assert_eq!(clamp_font(60.0), 48.0);
        assert_eq!(clamp_font(13.0), 13.0);
    }
}
