//! Reply filter: decides which terminal events may be written back to the PTY.
//!
//! Only fixed-format replies pass. Anything that could carry text chosen by the
//! remote side (title, clipboard) is dropped, so a hostile server cannot make
//! the terminal type into the shell.

use crate::event::{Event, WindowSize};
use crate::portix::theme::Theme;
use crate::term::{Config, Osc52};

pub const SCROLLBACK: usize = 10_000;

pub fn config() -> Config {
    Config { scrolling_history: SCROLLBACK, osc52: Osc52::Disabled, ..Default::default() }
}

/// `PtyWrite` passes through only because every upstream `PtyWrite` site is
/// fixed-format (numbers only). Any upstream merge that adds a `PtyWrite` must
/// be audited.
/// Color queries are answered from `theme`, so programs see the colors shown.
pub fn reply_for(event: &Event, size: WindowSize, theme: &Theme) -> Option<String> {
    match event {
        Event::PtyWrite(s) => Some(s.clone()),
        Event::TextAreaSizeRequest(f) => Some(f(size)),
        Event::ColorRequest(i, f) => Some(f(theme.rgb(*i))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn color_queries_report_the_theme() {
        let ask = Event::ColorRequest(257, Arc::new(|c| format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b)));
        let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 1, cell_height: 1 };
        assert_eq!(reply_for(&ask, size, &Theme::named("Dracula")).as_deref(), Some("282a36"));
        assert_eq!(reply_for(&ask, size, &Theme::named("Solarized Light")).as_deref(), Some("fdf6e3"));
    }
}
