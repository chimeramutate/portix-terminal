//! Terminal color schemes: the 16 ANSI colors plus foreground and background.
//! The presets match the Portix Flutter app.

use vte::ansi::Rgb;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    pub foreground: u32,
    pub background: u32,
    pub ansi: [u32; 16],
}

impl Default for Theme {
    fn default() -> Self {
        PRESETS[0]
    }
}

/// Background opacity for the view: 0.3..=1.0, and 1.0 for NaN.
pub fn clamp_opacity(opacity: f32) -> f32 {
    if opacity.is_nan() { 1. } else { opacity.clamp(0.3, 1.) }
}

const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

fn split(c: u32) -> Rgb {
    Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
}

impl Theme {
    /// The preset called `name`; the default for unknown names.
    pub fn named(name: &str) -> Theme {
        PRESETS.iter().find(|t| t.name == name.trim()).copied().unwrap_or_default()
    }

    /// Whether the background is light, for UI drawn over the terminal.
    pub fn is_light(&self) -> bool {
        let Rgb { r, g, b } = split(self.background);
        r as u32 * 299 + g as u32 * 587 + b as u32 * 114 > 128_000
    }

    /// Color for an index as `Event::ColorRequest` numbers them: 0-15 from
    /// the theme, 16-255 the xterm cube and grays, 256 foreground, 257
    /// background. Other indices return the foreground.
    pub fn rgb(&self, index: usize) -> Rgb {
        match index {
            0..=15 => split(self.ansi[index]),
            16..=231 => {
                let n = index - 16;
                Rgb { r: CUBE[n / 36], g: CUBE[n / 6 % 6], b: CUBE[n % 6] }
            },
            232..=255 => {
                let v = 8 + 10 * (index - 232) as u8;
                Rgb { r: v, g: v, b: v }
            },
            257 => split(self.background),
            _ => split(self.foreground),
        }
    }
}

pub const PRESETS: &[Theme] = &[
    Theme {
        name: "Portix",
        foreground: 0xD0E3FF,
        background: 0x060D18,
        ansi: [0x020814, 0xFF5E7A, 0x39D353, 0xFFC145, 0x3A78B7, 0xFF6BD6, 0x41E0F0, 0xD0E3FF, 0x5E7899, 0xFF7C9B, 0x49F5A5, 0xFFD37A, 0x69A3FF, 0xFF95E2, 0x71E9FF, 0xFFFFFF],
    },
    Theme {
        name: "Adwaita",
        foreground: 0x241F31,
        background: 0xFFFFFF,
        ansi: [0x241F31, 0xC01C28, 0x26A269, 0xA2734C, 0x1E78E4, 0x9841BB, 0x0AB9DC, 0xC0BFBC, 0x5E5C64, 0xED333B, 0x33D17A, 0xE9AD0C, 0x2A7BDE, 0xC061CB, 0x33C7DE, 0xF6F5F4],
    },
    Theme {
        name: "Adwaita Dark",
        foreground: 0xFFFFFF,
        background: 0x1E1E1E,
        ansi: [0x241F31, 0xC01C28, 0x2EC27E, 0xF5C211, 0x1E78E4, 0x9841BB, 0x0AB9DC, 0xC0BFBC, 0x5E5C64, 0xED333B, 0x57E389, 0xF8E45C, 0x51A1FF, 0xC061CB, 0x4FD2FD, 0xF6F5F4],
    },
    Theme {
        name: "Andromeda",
        foreground: 0xE5E5E5,
        background: 0x262A33,
        ansi: [0x000000, 0xCD3131, 0x05BC79, 0xE5E512, 0x2472C8, 0xBC3FBC, 0x0FA8CD, 0xE5E5E5, 0x666666, 0xCD3131, 0x05BC79, 0xE5E512, 0x2472C8, 0xBC3FBC, 0x0FA8CD, 0xE5E5E5],
    },
    Theme {
        name: "Argonaut",
        foreground: 0xFFFAF4,
        background: 0x0E1019,
        ansi: [0x232323, 0xFF000F, 0x8CE10B, 0xFFB900, 0x008DF8, 0x6D43A6, 0x00D8EB, 0xFFFFFF, 0x444444, 0xFF2740, 0xABE15B, 0xFFD242, 0x0092FF, 0x9A5FEB, 0x67FFF0, 0xFFFFFF],
    },
    Theme {
        name: "Catppuccin Mocha",
        foreground: 0xCDD6F4,
        background: 0x1E1E2E,
        ansi: [0x45475A, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xCBA6F7, 0x89DCEB, 0xBAC2DE, 0x585B70, 0xF38BA8, 0xA6E3A1, 0xF9E2AF, 0x89B4FA, 0xCBA6F7, 0x89DCEB, 0xA6ADC8],
    },
    Theme {
        name: "Dracula",
        foreground: 0xF8F8F2,
        background: 0x282A36,
        ansi: [0x21222C, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2, 0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFF87, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF],
    },
    Theme {
        name: "Nord",
        foreground: 0xD8DEE9,
        background: 0x2E3440,
        ansi: [0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0, 0x4C566A, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x8FBCBB, 0xECEFF4],
    },
    Theme {
        name: "Solarized Dark",
        foreground: 0x839496,
        background: 0x002B36,
        ansi: [0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, 0x586E75, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3],
    },
    Theme {
        name: "Solarized Light",
        foreground: 0x657B83,
        background: 0xFDF6E3,
        ansi: [0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, 0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3],
    },
    Theme {
        name: "Gruvbox Dark",
        foreground: 0xEBDBB2,
        background: 0x282828,
        ansi: [0x282828, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984, 0x928374, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2],
    },
    Theme {
        name: "Tokyo Night",
        foreground: 0xC0CAF5,
        background: 0x1A1B26,
        ansi: [0x15161E, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xA9B1D6, 0x414868, 0xF7768E, 0x9ECE6A, 0xE0AF68, 0x7AA2F7, 0xBB9AF7, 0x7DCFFF, 0xC0CAF5],
    },
    Theme {
        name: "Monokai",
        foreground: 0xF8F8F2,
        background: 0x272822,
        ansi: [0x272822, 0xF92672, 0xA6E22E, 0xF4BF75, 0x66D9E8, 0xAE81FF, 0xA1EFE4, 0xF8F8F2, 0x75715E, 0xF92672, 0xA6E22E, 0xF4BF75, 0x66D9E8, 0xAE81FF, 0xA1EFE4, 0xF9F8F5],
    },
    Theme {
        name: "One Dark",
        foreground: 0xABB2BF,
        background: 0x282C34,
        ansi: [0x282C34, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xABB2BF, 0x5C6370, 0xE06C75, 0x98C379, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xFFFFFF],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_samples() {
        let t = Theme::named("Dracula");
        assert_eq!(t.rgb(257), Rgb { r: 0x28, g: 0x2a, b: 0x36 });
        assert_eq!(t.rgb(256), Rgb { r: 0xf8, g: 0xf8, b: 0xf2 });
        assert_eq!(t.rgb(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(t.rgb(231), Rgb { r: 255, g: 255, b: 255 });
        assert_eq!(t.rgb(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(t.rgb(999), t.rgb(256));
    }

    #[test]
    fn names_are_unique_and_unknown_falls_back() {
        let mut names: Vec<_> = PRESETS.iter().map(|t| t.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PRESETS.len());
        assert_eq!(Theme::named("nope"), Theme::default());
        assert_eq!(Theme::named(" Nord ").name, "Nord");
    }

    #[test]
    fn opacity_is_bounded() {
        assert_eq!(clamp_opacity(0.8), 0.8);
        assert_eq!(clamp_opacity(0.), 0.3);
        assert_eq!(clamp_opacity(7.), 1.);
        assert_eq!(clamp_opacity(f32::NAN), 1.);
    }

    #[test]
    fn light_and_dark() {
        assert!(Theme::named("Solarized Light").is_light());
        assert!(!Theme::named("Dracula").is_light());
    }
}
