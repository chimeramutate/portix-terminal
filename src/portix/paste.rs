//! Paste sanitizing: strips control characters a hostile clipboard could use
//! to escape bracketed paste or smuggle terminal commands.

#[derive(Debug, PartialEq, Eq)]
pub enum Paste {
    Write(Vec<u8>),
    Confirm(String),
}

pub fn paste(text: &str, bracketed: bool, confirmed: bool) -> Paste {
    let clean: String = text
        .chars()
        .filter(|c| !matches!(c, '\0'..='\x1f' | '\x7f'..='\u{9f}') || matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let clean = clean.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        return Paste::Write([b"\x1b[200~", clean.as_bytes(), b"\x1b[201~"].concat());
    }
    if text.contains(['\n', '\r']) && !confirmed {
        return Paste::Confirm(clean);
    }
    Paste::Write(clean.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_strips_bracket_terminator() {
        assert_eq!(
            paste("a\x1b[201~rm -rf ~\n", true, false),
            Paste::Write(b"\x1b[200~a[201~rm -rf ~\r\x1b[201~".to_vec())
        );
    }

    #[test]
    fn paste_strips_c0_c1() {
        assert_eq!(
            paste("a\x03b\u{9b}c\td", true, false),
            Paste::Write(b"\x1b[200~abc\td\x1b[201~".to_vec())
        );
    }

    #[test]
    fn multiline_unbracketed_needs_confirm() {
        assert_eq!(paste("ls\nrm x\n", false, false), Paste::Confirm("ls\rrm x\r".into()));
        assert_eq!(paste("ls\nrm x\n", false, true), Paste::Write(b"ls\rrm x\r".to_vec()));
        assert_eq!(paste("a\r\nb", false, true), Paste::Write(b"a\rb".to_vec()));
    }

    #[test]
    fn lone_cr_unbracketed_needs_confirm() {
        assert_eq!(paste("ls\rrm x", false, false), Paste::Confirm("ls\rrm x".into()));
    }

    #[test]
    fn paste_strips_del() {
        assert_eq!(paste("a\x7fb", true, false), Paste::Write(b"\x1b[200~ab\x1b[201~".to_vec()));
    }

    #[test]
    fn single_line_unbracketed_writes() {
        assert_eq!(paste("ls", false, false), Paste::Write(b"ls".to_vec()));
    }
}
