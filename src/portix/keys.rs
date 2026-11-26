//! Key to byte encoding. Plain parameters, no UI types.

pub fn key_bytes(
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    // CSI normally, SS3 in application cursor mode.
    let cur = |c: char| format!("\x1b{}{c}", if app_cursor { 'O' } else { '[' });
    let s: String = match key {
        "enter" => "\r".into(),
        "backspace" => "\x7f".into(),
        "escape" => "\x1b".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "space" if ctrl => "\0".into(),
        "space" => " ".into(),
        "up" => cur('A'),
        "down" => cur('B'),
        "right" => cur('C'),
        "left" => cur('D'),
        "home" => cur('H'),
        "end" => cur('F'),
        "pageup" => "\x1b[5~".into(),
        "pagedown" => "\x1b[6~".into(),
        "delete" => "\x1b[3~".into(),
        "f1" => "\x1bOP".into(),
        "f2" => "\x1bOQ".into(),
        "f3" => "\x1bOR".into(),
        "f4" => "\x1bOS".into(),
        "f5" => "\x1b[15~".into(),
        "f6" => "\x1b[17~".into(),
        "f7" => "\x1b[18~".into(),
        "f8" => "\x1b[19~".into(),
        "f9" => "\x1b[20~".into(),
        "f10" => "\x1b[21~".into(),
        "f11" => "\x1b[23~".into(),
        "f12" => "\x1b[24~".into(),
        _ => {
            let mut chars = key_char?.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                key_char?.into()
            } else if ctrl && matches!(c.to_ascii_uppercase(), '@'..='_') {
                char::from(c.to_ascii_uppercase() as u8 & 0x1f).into()
            } else {
                c.into()
            }
        }
    };
    Some(if alt { format!("\x1b{s}") } else { s }.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(key: &str, ch: Option<&str>, ctrl: bool, alt: bool, app: bool) -> Option<Vec<u8>> {
        key_bytes(key, ch, ctrl, alt, false, app)
    }

    #[test]
    fn keys() {
        assert_eq!(k("enter", None, false, false, false), Some(b"\r".to_vec()));
        assert_eq!(k("backspace", None, false, false, false), Some(b"\x7f".to_vec()));
        assert_eq!(k("c", Some("c"), true, false, false), Some(b"\x03".to_vec()));
        assert_eq!(k("x", Some("x"), false, true, false), Some(b"\x1bx".to_vec()));
        assert_eq!(k("up", None, false, false, false), Some(b"\x1b[A".to_vec()));
        assert_eq!(k("up", None, false, false, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(k("a", Some("a"), false, false, false), Some(b"a".to_vec()));
        assert_eq!(k("f5", None, false, false, false), Some(b"\x1b[15~".to_vec()));
    }

    #[test]
    fn extras() {
        assert_eq!(key_bytes("tab", None, false, false, true, false), Some(b"\x1b[Z".to_vec()));
        assert_eq!(k("space", Some(" "), true, false, false), Some(b"\x00".to_vec()));
        assert_eq!(k("[", Some("["), true, false, false), Some(b"\x1b".to_vec()));
        assert_eq!(k("home", None, false, false, true), Some(b"\x1bOH".to_vec()));
        assert_eq!(k("delete", None, false, true, false), Some(b"\x1b\x1b[3~".to_vec()));
        assert_eq!(k("shift", None, false, false, false), None);
    }
}
