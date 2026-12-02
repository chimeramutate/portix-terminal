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

/// The clamped new size, or None when it equals `current` (nothing to do).
pub fn font_change(current: f32, requested: f32) -> Option<f32> {
    Some(clamp_font(requested)).filter(|&s| s != current)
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

/// Re-runs `query` after the grid changed (new output, resize) and keeps the
/// old current match current: its start shifted up by the history growth since
/// `history` was taken. Not found (reflow, cleared, history at its cap) → the
/// old index, clamped.
pub fn refresh<T>(
    term: &Term<T>,
    query: &str,
    old: &[Match],
    current: usize,
    history: usize,
) -> (Vec<Match>, usize) {
    let found = matches(term, query);
    let grown = term.grid().history_size() as i32 - history as i32;
    let i = old
        .get(current)
        .map(|m| Point::new(m.start().line - grown, m.start().column))
        .and_then(|p| found.iter().position(|m| *m.start() == p))
        .unwrap_or(current.min(found.len().saturating_sub(1)));
    (found, i)
}

/// Moves matches up by `grown` lines of new history, so they stay on their
/// text between full re-searches.
pub fn shift(matches: &mut [Match], grown: i32) {
    for m in matches {
        let (s, e) = (*m.start(), *m.end());
        *m = Point::new(s.line - grown, s.column)..=Point::new(e.line - grown, e.column);
    }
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

    /// Text under a match, for checking that refreshed matches still cover the query.
    fn text_at<T>(t: &Term<T>, m: &Match) -> String {
        let (s, e) = (m.start(), m.end());
        (s.column.0..=e.column.0).map(|c| t.grid()[s.line][Column(c)].c).collect()
    }

    #[test]
    fn refresh_follows_output_into_history() {
        let mut t = term("a\r\nneedle one\r\nb\r\nneedle two");
        let before = matches(&t, "needle");
        let history = t.grid().history_size();
        // Current = "needle one"; then push enough lines to scroll both into history.
        let more: String = (0..30).map(|n| format!("\r\nx{n}")).collect();
        Processor::<StdSyncHandler>::new().advance(&mut t, more.as_bytes());
        assert!(t.grid().history_size() > history);
        assert_ne!(text_at(&t, &before[0]), "needle", "stale points drift");
        let (after, cur) = refresh(&t, "needle", &before, 0, history);
        assert_eq!(after.len(), 2);
        assert!(after.iter().all(|m| text_at(&t, m).eq_ignore_ascii_case("needle")));
        assert_eq!(cur, 0);
        let grown = (t.grid().history_size() - history) as i32;
        assert_eq!(after[cur].start().line, before[0].start().line - grown);
    }

    #[test]
    fn shift_follows_history_growth() {
        let mut t = term("a\r\nneedle one\r\nb\r\nneedle two");
        let mut ms = matches(&t, "needle");
        let history = t.grid().history_size();
        let more: String = (0..30).map(|n| format!("\r\nx{n}")).collect();
        Processor::<StdSyncHandler>::new().advance(&mut t, more.as_bytes());
        let grown = t.grid().history_size() - history;
        assert!(grown > 0);
        let old = ms.clone();
        shift(&mut ms, grown as i32);
        for (m, o) in ms.iter().zip(&old) {
            assert_eq!(m.start().line, o.start().line - grown);
            assert_eq!(text_at(&t, m), "needle");
        }
    }

    #[test]
    fn refresh_clamps_when_matches_vanish() {
        let t = term("needle");
        let before = matches(&term("needle\r\nneedle\r\nneedle"), "needle");
        let (after, cur) = refresh(&t, "needle", &before, 2, 0);
        assert_eq!((after.len(), cur), (1, 0));
        let (none, cur) = refresh(&t, "zzz", &before, 2, 0);
        assert_eq!((none.len(), cur), (0, 0));
    }

    #[test]
    fn font_size_clamps() {
        assert_eq!(clamp_font(4.0), 8.0);
        assert_eq!(clamp_font(60.0), 48.0);
        assert_eq!(clamp_font(13.0), 13.0);
        // At a bound, zooming further is a no-op (no forced PTY resize).
        assert_eq!(font_change(48.0, 49.0), None);
        assert_eq!(font_change(8.0, 7.0), None);
        assert_eq!(font_change(13.0, 13.0), None);
        assert_eq!(font_change(13.0, 14.0), Some(14.0));
        assert_eq!(font_change(47.0, 60.0), Some(48.0));
    }
}
