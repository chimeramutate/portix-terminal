//! Reply filter: decides which terminal events may be written back to the PTY.
//!
//! Only fixed-format replies pass. Anything that could carry text chosen by the
//! remote side (title, clipboard) is dropped, so a hostile server cannot make
//! the terminal type into the shell.

use vte::ansi::Rgb;

use crate::event::{Event, WindowSize};
use crate::term::{Config, Osc52};

pub const SCROLLBACK: usize = 10_000;

pub fn config() -> Config {
    Config { scrolling_history: SCROLLBACK, osc52: Osc52::Disabled, ..Default::default() }
}

/// `PtyWrite` passes through only because every upstream `PtyWrite` site is
/// fixed-format (numbers only). Any upstream merge that adds a `PtyWrite` must
/// be audited.
pub fn reply_for(event: &Event, size: WindowSize) -> Option<String> {
    match event {
        Event::PtyWrite(s) => Some(s.clone()),
        Event::TextAreaSizeRequest(f) => Some(f(size)),
        Event::ColorRequest(i, f) => Some(f(ansi_rgb(*i))),
        _ => None,
    }
}

// Nord: readable on the 0x1e2230 background.
const STANDARD: [(u8, u8, u8); 16] = [
    (0x3b, 0x42, 0x52),
    (0xbf, 0x61, 0x6a),
    (0xa3, 0xbe, 0x8c),
    (0xeb, 0xcb, 0x8b),
    (0x81, 0xa1, 0xc1),
    (0xb4, 0x8e, 0xad),
    (0x88, 0xc0, 0xd0),
    (0xe5, 0xe9, 0xf0),
    (0x61, 0x6e, 0x88),
    (0xbf, 0x61, 0x6a),
    (0xa3, 0xbe, 0x8c),
    (0xeb, 0xcb, 0x8b),
    (0x81, 0xa1, 0xc1),
    (0xb4, 0x8e, 0xad),
    (0x8f, 0xbc, 0xbb),
    (0xec, 0xef, 0xf4),
];

const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Colour for an index as used by `Event::ColorRequest`. Unknown indices
/// return the foreground.
pub fn ansi_rgb(index: usize) -> Rgb {
    let (r, g, b) = match index {
        0..=15 => STANDARD[index],
        16..=231 => {
            let n = index - 16;
            (CUBE[n / 36], CUBE[n / 6 % 6], CUBE[n % 6])
        },
        232..=255 => {
            let v = 8 + 10 * (index - 232) as u8;
            (v, v, v)
        },
        257 => (0x1e, 0x22, 0x30),
        _ => (0xd8, 0xde, 0xe9),
    };
    Rgb { r, g, b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_rgb_samples() {
        assert_eq!(ansi_rgb(1), Rgb { r: 0xbf, g: 0x61, b: 0x6a });
        assert_eq!(ansi_rgb(8), Rgb { r: 0x61, g: 0x6e, b: 0x88 });
        assert_eq!(ansi_rgb(14), Rgb { r: 0x8f, g: 0xbc, b: 0xbb });
        assert_eq!(ansi_rgb(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(ansi_rgb(231), Rgb { r: 255, g: 255, b: 255 });
        assert_eq!(ansi_rgb(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(ansi_rgb(255), Rgb { r: 238, g: 238, b: 238 });
        assert_eq!(ansi_rgb(256), Rgb { r: 0xd8, g: 0xde, b: 0xe9 });
        assert_eq!(ansi_rgb(257), Rgb { r: 0x1e, g: 0x22, b: 0x30 });
        assert_eq!(ansi_rgb(258), ansi_rgb(256));
    }
}
