use crate::config::Rgba;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePreset {
    pub name: &'static str,
    pub description: &'static str,
    pub text: Rgba,
    pub outline: Rgba,
    pub background: Rgba,
}

const fn rgb(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 24) & 0xFF) as u8,
        g: ((hex >> 16) & 0xFF) as u8,
        b: ((hex >> 8) & 0xFF) as u8,
        a: (hex & 0xFF) as u8,
    }
}

pub const THEMES: &[ThemePreset] = &[
    ThemePreset {
        name: "solitude",
        description: "Solitude Dark (base05 text, base00 outline, base09 warm accent)",
        text: rgb(0xCACCCCFF),
        outline: rgb(0x0E1012FF),
        background: rgb(0x0E1012E6),
    },
    ThemePreset {
        name: "deltarune",
        description: "DeltaTune classic: white text, black outline, dark panel",
        text: rgb(0xFFFFFFFF),
        outline: rgb(0x000000FF),
        background: rgb(0x000000C8),
    },
    ThemePreset {
        name: "gameboy",
        description: "DMG Game Boy green",
        text: rgb(0x9BBC0FFF),
        outline: rgb(0x0F380FFF),
        background: rgb(0x0F380FE6),
    },
    ThemePreset {
        name: "amber",
        description: "Amber CRT terminal",
        text: rgb(0xFFB000FF),
        outline: rgb(0x2A1600FF),
        background: rgb(0x1A0D00E6),
    },
    ThemePreset {
        name: "gruvbox",
        description: "Gruvbox Dark",
        text: rgb(0xEBDBB2FF),
        outline: rgb(0x282828FF),
        background: rgb(0x282828E6),
    },
    ThemePreset {
        name: "nord",
        description: "Nord",
        text: rgb(0xECEFF4FF),
        outline: rgb(0x2E3440FF),
        background: rgb(0x2E3440E6),
    },
    ThemePreset {
        name: "dracula",
        description: "Dracula",
        text: rgb(0xF8F8F2FF),
        outline: rgb(0x282A36FF),
        background: rgb(0x282A36E6),
    },
    ThemePreset {
        name: "tokyo-night",
        description: "Tokyo Night",
        text: rgb(0xC0CAF5FF),
        outline: rgb(0x1A1B26FF),
        background: rgb(0x1A1B26E6),
    },
    ThemePreset {
        name: "catppuccin",
        description: "Catppuccin Mocha",
        text: rgb(0xCDD6F4FF),
        outline: rgb(0x1E1E2EFF),
        background: rgb(0x1E1E2EE6),
    },
];

const STYLIX_DESCRIPTION: &str = "Live palette from ~/.config/stylix/palette.json";

pub fn find(name: &str) -> Option<&'static ThemePreset> {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("custom") || name.eq_ignore_ascii_case("stylix")
    {
        return None;
    }
    THEMES.iter().find(|t| t.name.eq_ignore_ascii_case(name))
}

pub fn is_stylix(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("stylix")
}

pub fn stylix_palette_path() -> Option<std::path::PathBuf> {
    let base = if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        std::path::PathBuf::from(dir)
    } else {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))?;
        std::path::PathBuf::from(home).join(".config")
    };
    Some(base.join("stylix").join("palette.json"))
}

/// Parse a Stylix `palette.json` (base16 keys without `#`).
pub fn parse_stylix_palette(json: &str) -> Option<ThemePreset> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let get = |key: &str| -> Option<Rgba> {
        let raw = value.get(key)?.as_str()?;
        let mut text = raw.trim().trim_start_matches('#').to_string();
        if text.len() == 6 {
            text.push_str("FF");
        }
        if text.len() != 8 {
            return None;
        }
        let n = u32::from_str_radix(&text, 16).ok()?;
        Some(Rgba {
            r: (n >> 24) as u8,
            g: (n >> 16) as u8,
            b: (n >> 8) as u8,
            a: n as u8,
        })
    };
    let text = get("base05")?;
    let outline = get("base00")?;
    let background = Rgba { a: 0xE6, ..outline };
    Some(ThemePreset {
        name: "stylix",
        description: STYLIX_DESCRIPTION,
        text,
        outline,
        background,
    })
}

pub fn load_stylix_palette() -> Option<ThemePreset> {
    let path = stylix_palette_path()?;
    let json = std::fs::read_to_string(path).ok()?;
    parse_stylix_palette(&json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stylix_palette() {
        let json = r##"{"base00":"0e1012","base05":"cacccc","base09":"ba6b40"}"##;
        let p = parse_stylix_palette(json).unwrap();
        assert_eq!(p.text, rgb(0xCACCCCFF));
        assert_eq!(p.outline, rgb(0x0E1012FF));
        assert_eq!(p.background.a, 0xE6);
        assert!(parse_stylix_palette("{}").is_none());
    }
}
