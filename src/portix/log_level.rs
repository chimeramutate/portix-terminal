//! Finds log-level words in a row of text, so the view can color them.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

const WORDS: &[(&str, Level)] = &[
    ("ERROR", Level::Error),
    ("ERR", Level::Error),
    ("FATAL", Level::Error),
    ("CRITICAL", Level::Error),
    ("CRIT", Level::Error),
    ("PANIC", Level::Error),
    ("EMERG", Level::Error),
    ("ALERT", Level::Error),
    ("WARN", Level::Warn),
    ("WARNING", Level::Warn),
    ("INFO", Level::Info),
    ("NOTICE", Level::Info),
    ("DEBUG", Level::Debug),
    ("TRACE", Level::Debug),
];

/// Keys whose value may be a level in any case: `level=error`, `"lvl":"warn"`.
const KEYS: &[&str] = &["level", "lvl", "severity"];

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether `before` ends in a level key and its separator: `level=`,
/// `level="`, `"level":"`, `"level": "`, `level: `.
fn after_key(before: &str) -> bool {
    let s = before.strip_suffix('"').unwrap_or(before).trim_end();
    let Some(s) = s.strip_suffix(['=', ':']) else { return false };
    let s = s.trim_end();
    let s = s.strip_suffix('"').unwrap_or(s);
    KEYS.iter().any(|k| {
        let Some(cut) = s.len().checked_sub(k.len()).filter(|&c| s.is_char_boundary(c)) else { return false };
        s[cut..].eq_ignore_ascii_case(k) && !s[..cut].bytes().last().is_some_and(is_word)
    })
}

/// Whole-word log levels in `text`, as char ranges (one char per cell).
/// Upper case anywhere (`ERROR`, `[WARN]`, `<INFO>`); any case only as a
/// level key's value (`level=error`, `"level":"warn"`).
pub fn log_level_spans(text: &str) -> Vec<(Range<usize>, Level)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut chars) = (0, 0);
    while i < bytes.len() {
        if !is_word(bytes[i]) {
            // Count chars by their first byte; levels are ASCII.
            chars += usize::from(bytes[i] & 0xC0 != 0x80);
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_word(bytes[i]) {
            i += 1;
        }
        let word = &text[start..i];
        let level = WORDS
            .iter()
            .find(|(w, _)| *w == word || (w.eq_ignore_ascii_case(word) && after_key(&text[..start])))
            .map(|&(_, l)| l);
        if let Some(l) = level {
            out.push((chars..chars + word.len(), l));
        }
        chars += word.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use Level::*;

    /// The matched words; ASCII text, so char ranges are byte ranges.
    fn found(text: &str) -> Vec<(&str, Level)> {
        log_level_spans(text).into_iter().map(|(r, l)| (&text[r], l)).collect()
    }

    #[test]
    fn bare_upper_case_words() {
        assert_eq!(found("2024-01-01 ERROR db down"), vec![("ERROR", Error)]);
        assert_eq!(found("WARN x WARNING y"), vec![("WARN", Warn), ("WARNING", Warn)]);
        assert_eq!(found("INFO NOTICE DEBUG TRACE"), vec![("INFO", Info), ("NOTICE", Info), ("DEBUG", Debug), ("TRACE", Debug)]);
        assert_eq!(
            found("ERR FATAL CRITICAL CRIT PANIC EMERG ALERT"),
            ["ERR", "FATAL", "CRITICAL", "CRIT", "PANIC", "EMERG", "ALERT"].map(|w| (w, Error)).to_vec()
        );
    }

    #[test]
    fn bracketed_and_padded() {
        assert_eq!(found("[ERROR] x"), vec![("ERROR", Error)]);
        assert_eq!(found("<WARN> x"), vec![("WARN", Warn)]);
        assert_eq!(found("| INFO  | x"), vec![("INFO", Info)]);
        assert_eq!(found("E: DEBUG:"), vec![("DEBUG", Debug)]);
    }

    #[test]
    fn key_value_forms() {
        assert_eq!(found("ts=1 level=error msg=x"), vec![("error", Error)]);
        assert_eq!(found("lvl=info"), vec![("info", Info)]);
        assert_eq!(found("severity=ERROR"), vec![("ERROR", Error)]);
        assert_eq!(found("level=\"Warn\""), vec![("Warn", Warn)]);
        assert_eq!(found(r#"{"level":"warn","msg":"x"}"#), vec![("warn", Warn)]);
        assert_eq!(found(r#"{"level": "debug"}"#), vec![("debug", Debug)]);
        assert_eq!(found("level: info"), vec![("info", Info)]);
    }

    #[test]
    fn not_matched() {
        assert!(found("INFORMATION ERRORS WARNINGS").is_empty());
        assert!(found("an error, a warning, some info").is_empty());
        assert!(found("Error: x").is_empty());
        assert!(found("ERROR_CODE MY_INFO ERR2").is_empty());
        assert!(found("loglevel=error mylvl=info").is_empty());
        assert!(found("msg=error").is_empty());
    }

    #[test]
    fn ranges_count_chars_not_bytes() {
        assert_eq!(log_level_spans("é → ERROR"), vec![(4..9, Error)]);
    }
}
