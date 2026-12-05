//! Key to byte encoding. Plain parameters, no UI types.

/// A key that copies or pastes instead of reaching the shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clip {
    Copy,
    Paste,
}

/// Cmd+C and Cmd+V on macOS. Elsewhere Ctrl+C is the shell's interrupt, so
/// copy and paste are Ctrl+Shift+C and Ctrl+Shift+V, as in Linux terminals
/// and Windows Terminal, and Ctrl+Insert and Shift+Insert.
pub fn clip_key(key: &str, ctrl: bool, shift: bool, platform: bool, mac: bool) -> Option<Clip> {
    let key = key.to_ascii_lowercase();
    if mac {
        return match (platform, key.as_str()) {
            (true, "c") => Some(Clip::Copy),
            (true, "v") => Some(Clip::Paste),
            _ => None,
        };
    }
    match (ctrl, shift, key.as_str()) {
        (true, true, "c") | (true, false, "insert") => Some(Clip::Copy),
        (true, true, "v") | (false, true, "insert") => Some(Clip::Paste),
        _ => None,
    }
}

pub fn key_bytes(
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    // xterm's modifier parameter: 1 + Shift + 2·Alt + 4·Ctrl.
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    // CSI normally, SS3 in application cursor mode; with modifiers, CSI 1;m.
    let cur = |c: char| match (m, app_cursor) {
        (1, true) => format!("\x1bO{c}"),
        (1, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{m}{c}"),
    };
    let tilde = |n: u8| if m == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{m}~") };
    let ss3 = |c: char| if m == 1 { format!("\x1bO{c}") } else { format!("\x1b[1;{m}{c}") };
    let s: String = match key {
        "up" => return Some(cur('A').into_bytes()),
        "down" => return Some(cur('B').into_bytes()),
        "right" => return Some(cur('C').into_bytes()),
        "left" => return Some(cur('D').into_bytes()),
        "home" => return Some(cur('H').into_bytes()),
        "end" => return Some(cur('F').into_bytes()),
        "insert" => return Some(tilde(2).into_bytes()),
        "delete" => return Some(tilde(3).into_bytes()),
        "pageup" => return Some(tilde(5).into_bytes()),
        "pagedown" => return Some(tilde(6).into_bytes()),
        "f1" => return Some(ss3('P').into_bytes()),
        "f2" => return Some(ss3('Q').into_bytes()),
        "f3" => return Some(ss3('R').into_bytes()),
        "f4" => return Some(ss3('S').into_bytes()),
        "f5" => return Some(tilde(15).into_bytes()),
        "f6" => return Some(tilde(17).into_bytes()),
        "f7" => return Some(tilde(18).into_bytes()),
        "f8" => return Some(tilde(19).into_bytes()),
        "f9" => return Some(tilde(20).into_bytes()),
        "f10" => return Some(tilde(21).into_bytes()),
        "f11" => return Some(tilde(23).into_bytes()),
        "f12" => return Some(tilde(24).into_bytes()),
        "enter" => "\r".into(),
        // Ctrl+Backspace deletes a word in most shells as ^H.
        "backspace" if ctrl => "\x08".into(),
        "backspace" => "\x7f".into(),
        "escape" => "\x1b".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "space" if ctrl => "\0".into(),
        "space" => " ".into(),
        _ => {
            let mut chars = key_char?.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                key_char?.into()
            } else if ctrl {
                ctrl_char(c).map_or_else(|| c.to_string(), |b| char::from(b).to_string())
            } else {
                c.into()
            }
        }
    };
    Some(if alt { format!("\x1b{s}") } else { s }.into_bytes())
}

/// The control byte xterm sends for Ctrl with a printable key.
fn ctrl_char(c: char) -> Option<u8> {
    Some(match c.to_ascii_uppercase() {
        c @ '@'..='_' => c as u8 & 0x1f,
        '2' | ' ' => 0,
        '3' => 0x1b,
        '4' => 0x1c,
        '5' => 0x1d,
        '6' => 0x1e,
        '7' | '/' | '-' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(key: &str, ch: Option<&str>, ctrl: bool, alt: bool, app: bool) -> Option<Vec<u8>> {
        key_bytes(key, ch, ctrl, alt, false, app)
    }

    #[test]
    fn copy_and_paste_keys() {
        assert_eq!(clip_key("c", false, false, true, true), Some(Clip::Copy));
        assert_eq!(clip_key("v", false, false, true, true), Some(Clip::Paste));
        assert_eq!(clip_key("c", true, false, false, true), None, "Ctrl+C on macOS is the shell's");
        assert_eq!(clip_key("c", true, true, false, false), Some(Clip::Copy));
        assert_eq!(clip_key("C", true, true, false, false), Some(Clip::Copy));
        assert_eq!(clip_key("v", true, true, false, false), Some(Clip::Paste));
        assert_eq!(clip_key("insert", false, true, false, false), Some(Clip::Paste));
        assert_eq!(clip_key("insert", true, false, false, false), Some(Clip::Copy));
        assert_eq!(clip_key("c", true, false, false, false), None, "Ctrl+C stays the interrupt");
        assert_eq!(clip_key("v", true, false, false, false), None);
        assert_eq!(clip_key("c", false, false, true, false), None, "the Super key is not copy on Linux");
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
        assert_eq!(k("shift", None, false, false, false), None);
    }

    #[test]
    fn modified_keys() {
        // Ctrl+Left / Right: word movement in shells and editors.
        assert_eq!(k("left", None, true, false, false), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(k("right", None, true, false, true), Some(b"\x1b[1;5C".to_vec()), "modifiers win over SS3");
        assert_eq!(key_bytes("up", None, false, false, true, false), Some(b"\x1b[1;2A".to_vec()));
        assert_eq!(k("left", None, false, true, false), Some(b"\x1b[1;3D".to_vec()));
        assert_eq!(key_bytes("end", None, true, false, true, false), Some(b"\x1b[1;6F".to_vec()));
        assert_eq!(k("pageup", None, true, false, false), Some(b"\x1b[5;5~".to_vec()));
        assert_eq!(k("delete", None, false, true, false), Some(b"\x1b[3;3~".to_vec()));
        assert_eq!(key_bytes("f1", None, false, false, true, false), Some(b"\x1b[1;2P".to_vec()));
        assert_eq!(k("f5", None, true, false, false), Some(b"\x1b[15;5~".to_vec()));
        assert_eq!(k("insert", None, false, false, false), Some(b"\x1b[2~".to_vec()));
    }

    #[test]
    fn control_punctuation() {
        assert_eq!(k("/", Some("/"), true, false, false), Some(vec![0x1f]));
        assert_eq!(k("-", Some("-"), true, false, false), Some(vec![0x1f]), "Ctrl+_ on a US keyboard");
        assert_eq!(k("_", Some("_"), true, false, false), Some(vec![0x1f]));
        assert_eq!(k("2", Some("2"), true, false, false), Some(vec![0]));
        assert_eq!(k("6", Some("6"), true, false, false), Some(vec![0x1e]));
        assert_eq!(k("8", Some("8"), true, false, false), Some(vec![0x7f]));
        assert_eq!(k("backspace", None, true, false, false), Some(vec![0x08]));
        assert_eq!(k("backspace", None, false, true, false), Some(b"\x1b\x7f".to_vec()));
        assert_eq!(k("1", Some("1"), true, false, false), Some(b"1".to_vec()));
    }
}
