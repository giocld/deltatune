use crate::config::Rgba;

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

pub fn find(name: &str) -> Option<&'static ThemePreset> {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("custom") {
        return None;
    }
    THEMES.iter().find(|t| t.name.eq_ignore_ascii_case(name))
}
