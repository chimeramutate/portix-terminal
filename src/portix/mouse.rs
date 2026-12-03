//! What the mouse means in the terminal view: which selection a click makes,
//! how fast a drag past the edge scrolls, and what the wheel sends to a
//! full-screen program. No UI here, so it is tested on its own.

use crate::selection::SelectionType;

/// One click selects by character (by rectangle with Option), two by word,
/// three by line, as in Terminal.app and iTerm2.
pub fn selection_type(click_count: usize, alt: bool) -> SelectionType {
    match click_count {
        0 | 1 if alt => SelectionType::Block,
        0 | 1 => SelectionType::Simple,
        2 => SelectionType::Semantic,
        _ => SelectionType::Lines,
    }
}

/// Lines to scroll while a selection drag is past the grid's edge: into the
/// history (positive) above `top`, toward the newest (negative) below
/// `bottom`, faster the further out, at most 10 a tick.
pub fn edge_scroll(y: f32, top: f32, bottom: f32, cell_h: f32) -> i32 {
    let lines = |d: f32| ((d / cell_h.max(1.)).ceil() as i32).clamp(1, 10);
    if y < top {
        lines(top - y)
    } else if y > bottom {
        -lines(y - bottom)
    } else {
        0
    }
}

/// The wheel in a full-screen program (less, journalctl, htop), which has
/// no scrollback: arrow keys, up for positive `lines`, in the cursor mode
/// the program asked for.
pub fn wheel_keys(lines: i32, app_cursor: bool) -> Vec<u8> {
    let key: &[u8] = match (lines > 0, app_cursor) {
        (true, true) => b"\x1bOA",
        (true, false) => b"\x1b[A",
        (false, true) => b"\x1bOB",
        (false, false) => b"\x1b[B",
    };
    key.repeat(lines.unsigned_abs().min(50) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_choose_the_selection() {
        assert_eq!(selection_type(1, false), SelectionType::Simple);
        assert_eq!(selection_type(1, true), SelectionType::Block);
        assert_eq!(selection_type(2, true), SelectionType::Semantic);
        assert_eq!(selection_type(3, false), SelectionType::Lines);
        assert_eq!(selection_type(5, false), SelectionType::Lines);
    }

    #[test]
    fn dragging_past_an_edge_scrolls_faster_further_out() {
        let (top, bottom, h) = (100., 500., 20.);
        assert_eq!(edge_scroll(300., top, bottom, h), 0);
        assert_eq!(edge_scroll(95., top, bottom, h), 1);
        assert_eq!(edge_scroll(40., top, bottom, h), 3);
        assert_eq!(edge_scroll(-5000., top, bottom, h), 10);
        assert_eq!(edge_scroll(545., top, bottom, h), -3);
    }

    #[test]
    fn wheel_in_full_screen_programs_sends_arrows() {
        assert_eq!(wheel_keys(2, false), b"\x1b[A\x1b[A");
        assert_eq!(wheel_keys(-1, true), b"\x1bOB");
        assert_eq!(wheel_keys(1000, false).len(), 50 * 3, "capped");
    }
}
