//! Caps OSC payloads before they reach vte.
//!
//! vte 0.15 with `std` collects OSC bytes into an uncapped `Vec`, so an
//! unterminated `ESC ]` grows memory without bound (S11). This filter drops
//! payload bytes past `MAX_OSC` and keeps the terminator. Its state persists
//! across reads because an OSC can span them.
//!
//! The states mirror vte: every ESC enters the escape state, which stays put
//! on C0, DEL, and bytes >= 0x80, and `]` there starts an OSC. vte does not
//! treat a lone C1 `0x9d` as OSC (ground decodes UTF-8, where 0x9d is a
//! continuation byte), so neither does this filter.

pub const MAX_OSC: usize = 4096;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    #[default]
    Ground,
    Esc,
    Osc(usize),
}

#[derive(Default, Debug)]
pub struct OscCap {
    st: St,
}

impl OscCap {
    /// Filters `buf` in place and returns the length of the kept prefix.
    pub fn filter(&mut self, buf: &mut [u8]) -> usize {
        let mut out = 0;
        for i in 0..buf.len() {
            let b = buf[i];
            let keep = match (self.st, b) {
                (_, 0x1b) => {
                    self.st = St::Esc;
                    true
                },
                (St::Osc(_), 0x07) | (_, 0x18 | 0x1a) => {
                    self.st = St::Ground;
                    true
                },
                (St::Osc(n), _) => {
                    self.st = St::Osc(n.saturating_add(1));
                    n < MAX_OSC
                },
                (St::Esc, b']') => {
                    self.st = St::Osc(0);
                    true
                },
                (St::Esc, 0x20..=0x7e) => {
                    self.st = St::Ground;
                    true
                },
                _ => true,
            };
            if keep {
                buf[out] = b;
                out += 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cap: &mut OscCap, input: &[u8]) -> Vec<u8> {
        let mut buf = input.to_vec();
        let n = cap.filter(&mut buf);
        buf.truncate(n);
        buf
    }

    #[test]
    fn non_osc_bytes_unchanged() {
        let text = "plain \x1b[31mred\x1b[0m ѝ\u{1d}\n".repeat(500);
        let mut text = text.into_bytes();
        // A 0x9d continuation byte (in "ѝ") followed by lots of text stays.
        text.extend(std::iter::repeat_n(b'x', 10_000));
        assert_eq!(run(&mut OscCap::default(), &text), text);
    }

    #[test]
    fn short_osc_unchanged() {
        let s = b"\x1b]0;title\x07after\x1b]8;;http://x\x1b\\link";
        assert_eq!(run(&mut OscCap::default(), s), s);
    }

    #[test]
    fn long_osc_capped_with_bel() {
        let mut s = b"\x1b]0;".to_vec();
        s.extend(std::iter::repeat_n(b'a', 10_000));
        s.extend(b"\x07ok");
        let out = run(&mut OscCap::default(), &s);
        assert_eq!(out.len(), 2 + MAX_OSC + 1 + 2);
        assert!(out.ends_with(b"\x07ok"));
    }

    #[test]
    fn long_osc_capped_with_st() {
        let mut s = b"\x1b]2;".to_vec();
        s.extend(std::iter::repeat_n(b'a', 10_000));
        s.extend(b"\x1b\\ok");
        let out = run(&mut OscCap::default(), &s);
        assert_eq!(out.len(), 2 + MAX_OSC + 2 + 2);
        assert!(out.ends_with(b"\x1b\\ok"));
    }

    #[test]
    fn can_and_sub_end_osc() {
        for t in [0x18u8, 0x1a] {
            let mut cap = OscCap::default();
            let mut s = b"\x1b]0;".to_vec();
            s.extend(std::iter::repeat_n(b'a', 5000));
            s.push(t);
            s.extend(std::iter::repeat_n(b'b', 5000));
            let out = run(&mut cap, &s);
            assert_eq!(out.len(), 2 + MAX_OSC + 1 + 5000);
        }
    }

    #[test]
    fn chunk_splits_match_whole() {
        let mut s = b"x\x1b".to_vec();
        s.push(b']');
        s.extend(std::iter::repeat_n(b'a', 6000));
        s.extend(b"\x1b");
        s.extend(b"\\tail\x1b]0;t\x07");
        let whole = run(&mut OscCap::default(), &s);
        for size in [1, 2, 3, 7, 4095, 4097] {
            let mut cap = OscCap::default();
            let split: Vec<u8> = s.chunks(size).flat_map(|c| run(&mut cap, c)).collect();
            assert_eq!(split, whole, "chunk size {size}");
        }
        assert!(whole.ends_with(b"\x1b\\tail\x1b]0;t\x07"));
    }

    #[test]
    fn esc_state_survives_c0_like_vte() {
        // vte stays in escape on C0, so `ESC \n ]` still opens an OSC.
        let mut s = b"\x1b\n]".to_vec();
        s.extend(std::iter::repeat_n(b'a', 6000));
        assert_eq!(run(&mut OscCap::default(), &s).len(), 3 + MAX_OSC);
    }
}
