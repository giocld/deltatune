use crate::theme;
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const WHITE: Rgba = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    pub const BLACK: Rgba = Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
    }
}

pub fn parse_hex_color(text: &str) -> Result<Rgba, String> {
    let s = text.trim().trim_start_matches('#');
    let expanded = match s.len() {
        3 => format!("{0}{0}{1}{1}{2}{2}FF", &s[0..1], &s[1..2], &s[2..3]),
        4 => format!(
            "{0}{0}{1}{1}{2}{2}{3}{3}",
            &s[0..1],
            &s[1..2],
            &s[2..3],
            &s[3..4]
        ),
        6 => format!("{s}FF"),
        8 => s.to_string(),
        _ => return Err(format!("invalid color '{text}'")),
    };
    let n = u32::from_str_radix(&expanded, 16).map_err(|_| format!("invalid color '{text}'"))?;
    Ok(Rgba {
        r: (n >> 24) as u8,
        g: (n >> 16) as u8,
        b: (n >> 8) as u8,
        a: n as u8,
    })
}

pub fn parse_color(text: &str) -> Result<Rgba, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('#')
        || trimmed.chars().all(|c| c.is_ascii_hexdigit()) && trimmed.len() >= 3
    {
        if let Ok(c) = parse_hex_color(trimmed) {
            return Ok(c);
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    let hex: u32 = match lower.as_str() {
        "white" => 0xFFFFFFFF,
        "black" => 0x000000FF,
        "transparent" | "none" | "clear" => 0x00000000,
        "red" => 0xFF0000FF,
        "green" => 0x008000FF,
        "lime" => 0x00FF00FF,
        "blue" => 0x0000FFFF,
        "yellow" => 0xFFFF00FF,
        "orange" => 0xFFA500FF,
        "purple" => 0x800080FF,
        "pink" => 0xFFC0CBFF,
        "cyan" | "aqua" => 0x00FFFFFF,
        "magenta" | "fuchsia" => 0xFF00FFFF,
        "gray" | "grey" => 0x808080FF,
        "silver" => 0xC0C0C0FF,
        "maroon" => 0x800000FF,
        "olive" => 0x808000FF,
        "teal" => 0x008080FF,
        "navy" => 0x000080FF,
        "gold" => 0xFFD700FF,
        "violet" => 0xEE82EEFF,
        "indigo" => 0x4B0082FF,
        "coral" => 0xFF7F50FF,
        "salmon" => 0xFA8072FF,
        "tomato" => 0xFF6347FF,
        "crimson" => 0xDC143CFF,
        "brown" => 0xA52A2AFF,
        "beige" => 0xF5F5DCFF,
        "ivory" => 0xFFFFF0FF,
        "khaki" => 0xF0E68CFF,
        "lavender" => 0xE6E6FAFF,
        "turquoise" => 0x40E0D0FF,
        "skyblue" => 0x87CEEBFF,
        "slategray" | "slategrey" => 0x708090FF,
        "darkgray" | "darkgrey" => 0xA9A9A9FF,
        "lightgray" | "lightgrey" => 0xD3D3D3FF,
        "whitesmoke" => 0xF5F5F5FF,
        _ => {
            if lower == "accent" {
                return Ok(Rgba::WHITE);
            }
            return Err(format!(
                "invalid color '{text}' (use #RGB/#RGBA/#RRGGBB/#RRGGBBAA, a color name, or 'accent')"
            ));
        }
    };
    Ok(Rgba {
        r: (hex >> 24) as u8,
        g: (hex >> 16) as u8,
        b: (hex >> 8) as u8,
        a: hex as u8,
    })
}

/// Mix `accent` into `base` by `amount` (0..=1).
pub fn mix_color(base: Rgba, accent: Rgba, amount: f32) -> Rgba {
    let t = amount.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| -> u8 { (a as f32 + (b as f32 - a as f32) * t).round() as u8 };
    Rgba {
        r: mix(base.r, accent.r),
        g: mix(base.g, accent.g),
        b: mix(base.b, accent.b),
        a: base.a,
    }
}

/// Dark tinted shade used for the outline when deriving from an accent/text color.
pub fn derive_outline(accent: Rgba) -> Rgba {
    mix_color(
        Rgba {
            r: 4,
            g: 5,
            b: 6,
            a: 255,
        },
        accent,
        0.20,
    )
}

/// Dark tinted translucent panel used for the background when deriving from an accent/text color.
pub fn derive_background(accent: Rgba) -> Rgba {
    let c = mix_color(
        Rgba {
            r: 14,
            g: 16,
            b: 18,
            a: 230,
        },
        accent,
        0.24,
    );
    Rgba { a: 230, ..c }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpec {
    Rgba(Rgba),
    Accent,
    Auto,
}

impl ColorSpec {
    pub fn resolve(&self, accent: Option<Rgba>, fallback: Rgba) -> Rgba {
        match self {
            ColorSpec::Rgba(c) => *c,
            ColorSpec::Accent => accent.unwrap_or(fallback),
            ColorSpec::Auto => accent.unwrap_or(fallback),
        }
    }
}

impl fmt::Display for ColorSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ColorSpec::Rgba(c) => write!(f, "{}", c.to_hex()),
            ColorSpec::Accent => write!(f, "accent"),
            ColorSpec::Auto => write!(f, "auto"),
        }
    }
}

impl Serialize for ColorSpec {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ColorSpec::Rgba(c) => serializer.serialize_str(&c.to_hex()),
            ColorSpec::Accent => serializer.serialize_str("accent"),
            ColorSpec::Auto => serializer.serialize_str("auto"),
        }
    }
}

impl<'de> Deserialize<'de> for ColorSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let t = text.trim();
        if t.eq_ignore_ascii_case("accent") {
            Ok(ColorSpec::Accent)
        } else if t.eq_ignore_ascii_case("auto") {
            Ok(ColorSpec::Auto)
        } else {
            parse_color(&text)
                .map(ColorSpec::Rgba)
                .map_err(de::Error::custom)
        }
    }
}

fn de_accent<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Rgba>, D::Error> {
    let text = Option::<String>::deserialize(deserializer)?;
    match text {
        None => Ok(None),
        Some(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("none") => Ok(None),
        Some(s) => parse_color(&s).map(Some).map_err(de::Error::custom),
    }
}

fn ser_accent<S: Serializer>(value: &Option<Rgba>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(c) => serializer.serialize_str(&c.to_hex()),
        None => serializer.serialize_none(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vec2 {
    #[serde(rename = "X")]
    pub x: f32,
    #[serde(rename = "Y")]
    pub y: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Outline {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(rename = "Color")]
    pub color: ColorSpec,
    #[serde(rename = "Thickness")]
    pub thickness: i32,
}

impl Default for Outline {
    fn default() -> Self {
        Self {
            enabled: true,
            color: ColorSpec::Rgba(Rgba::BLACK),
            thickness: 1,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Background {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(rename = "Color")]
    pub color: ColorSpec,
    #[serde(rename = "CornerRadius")]
    pub corner_radius: i32,
    #[serde(rename = "PaddingX")]
    pub padding_x: i32,
    #[serde(rename = "PaddingY")]
    pub padding_y: i32,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            enabled: false,
            color: ColorSpec::Rgba(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 200,
            }),
            corner_radius: 4,
            padding_x: 6,
            padding_y: 2,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Animation {
    #[serde(rename = "AppearDuration")]
    pub appear_duration: f32,
    #[serde(rename = "DisappearDuration")]
    pub disappear_duration: f32,
    #[serde(rename = "DelayDuration")]
    pub delay_duration: f32,
    #[serde(rename = "SlideDistance")]
    pub slide_distance: f32,
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            appear_duration: 0.75,
            disappear_duration: 0.75,
            delay_duration: 0.5,
            slide_distance: 24.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    #[serde(rename = "Height")]
    pub height: i32,
    #[serde(rename = "Gap")]
    pub gap: i32,
    #[serde(rename = "Color")]
    pub color: ColorSpec,
    #[serde(rename = "Background")]
    pub background: ColorSpec,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            enabled: false,
            height: 2,
            gap: 4,
            color: ColorSpec::Auto,
            background: ColorSpec::Rgba(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0x66,
            }),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Marquee {
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    /// Scroll speed in font pixels per second.
    #[serde(rename = "Speed")]
    pub speed: f32,
    /// Gap between the end and the restarting copy, in font pixels.
    #[serde(rename = "Gap")]
    pub gap: f32,
    /// Seconds to hold still before scrolling starts.
    #[serde(rename = "Pause")]
    pub pause: f32,
}

impl Default for Marquee {
    fn default() -> Self {
        Self {
            enabled: false,
            speed: 30.0,
            gap: 32.0,
            pause: 1.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(rename = "Theme")]
    pub theme: String,
    #[serde(
        rename = "Accent",
        default,
        deserialize_with = "de_accent",
        serialize_with = "ser_accent"
    )]
    pub accent: Option<Rgba>,
    #[serde(rename = "ScaleFactor")]
    pub scale_factor: i32,
    #[serde(rename = "Position")]
    pub position: Vec2,
    #[serde(rename = "Offset")]
    pub offset: Vec2,
    #[serde(rename = "ScreenName")]
    pub screen_name: String,
    /// Maximum overlay width as a fraction of the output width; 0 disables the cap.
    #[serde(rename = "MaxWidth")]
    pub max_width: f32,
    #[serde(rename = "ShowArtistName")]
    pub show_artist_name: bool,
    #[serde(rename = "ShowPlaybackStatus")]
    pub show_playback_status: bool,
    /// Windows only: show the notification-area tray icon.
    #[serde(rename = "TrayIcon")]
    pub tray_icon: bool,
    #[serde(rename = "HideAutomatically")]
    pub hide_automatically: Option<f32>,
    #[serde(rename = "TextColor")]
    pub text_color: ColorSpec,
    #[serde(rename = "Outline")]
    pub outline: Outline,
    #[serde(rename = "Background")]
    pub background: Background,
    #[serde(rename = "WindowOpacity")]
    pub window_opacity: f64,
    #[serde(rename = "Animation")]
    pub animation: Animation,
    #[serde(rename = "Progress")]
    pub progress: Progress,
    #[serde(rename = "Marquee")]
    pub marquee: Marquee,
    #[serde(rename = "Format")]
    pub format: String,
    #[serde(rename = "PreferredPlayers")]
    pub preferred_players: Vec<String>,
    #[serde(rename = "IgnorePlayers")]
    pub ignore_players: Vec<String>,
    #[serde(skip)]
    pub stylix_palette: Option<theme::ThemePreset>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: String::new(),
            accent: None,
            scale_factor: 2,
            position: Vec2 { x: 0.975, y: 0.025 },
            offset: Vec2::default(),
            screen_name: String::new(),
            max_width: 0.92,
            show_artist_name: true,
            show_playback_status: false,
            tray_icon: true,
            hide_automatically: Some(5.0),
            text_color: ColorSpec::Rgba(Rgba::WHITE),
            outline: Outline::default(),
            background: Background::default(),
            window_opacity: 1.0,
            animation: Animation::default(),
            progress: Progress::default(),
            marquee: Marquee::default(),
            format: String::new(),
            preferred_players: Vec::new(),
            ignore_players: Vec::new(),
            stylix_palette: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Result<(Self, String), String> {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut settings: Settings = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        settings.normalize();
        Ok((settings, raw))
    }

    pub fn normalize(&mut self) {
        self.refresh_stylix();
        self.scale_factor = self.scale_factor.clamp(1, 16);
        self.outline.thickness = self.outline.thickness.clamp(0, 8);
        self.background.corner_radius = self.background.corner_radius.max(0);
        self.background.padding_x = self.background.padding_x.max(0);
        self.background.padding_y = self.background.padding_y.max(0);
        if self.window_opacity.is_nan() || self.window_opacity < 0.05 {
            self.window_opacity = 1.0;
        }
        self.window_opacity = self.window_opacity.clamp(0.05, 1.0);
        self.animation.appear_duration = self.animation.appear_duration.max(0.0);
        self.animation.disappear_duration = self.animation.disappear_duration.max(0.0);
        self.animation.delay_duration = self.animation.delay_duration.max(0.0);
        if let Some(hide) = self.hide_automatically {
            self.hide_automatically = Some(hide.max(0.0));
        }
        if self.max_width.is_nan() || self.max_width <= 0.0 {
            self.max_width = 0.0;
        } else {
            self.max_width = self.max_width.clamp(0.1, 1.0);
        }
        self.progress.height = self.progress.height.clamp(1, 16);
        self.progress.gap = self.progress.gap.clamp(0, 32);
        self.marquee.speed = if self.marquee.speed > 0.0 {
            self.marquee.speed.clamp(2.0, 400.0)
        } else {
            30.0
        };
        self.marquee.gap = self.marquee.gap.clamp(0.0, 1024.0);
        self.marquee.pause = self.marquee.pause.clamp(0.0, 30.0);
        let trimmed = self.theme.trim().to_string();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case("custom")
            && !theme::is_stylix(&trimmed)
            && theme::find(&trimmed).is_none()
        {
            self.theme.clear();
        }
    }

    pub fn refresh_stylix(&mut self) {
        self.stylix_palette = theme::load_stylix_palette();
    }

    pub fn active_theme(&self) -> Option<&theme::ThemePreset> {
        if theme::is_stylix(&self.theme) {
            return self
                .stylix_palette
                .as_ref()
                .or_else(|| theme::find("solitude"));
        }
        theme::find(&self.theme)
    }

    pub fn effective_text_color(&self) -> Rgba {
        if let Some(accent) = self.accent {
            return accent;
        }
        if let Some(preset) = self.active_theme() {
            return preset.text;
        }
        self.text_color.resolve(None, Rgba::WHITE)
    }

    pub fn effective_outline_color(&self) -> Rgba {
        if let Some(accent) = self.accent {
            return derive_outline(accent);
        }
        if let Some(preset) = self.active_theme() {
            return preset.outline;
        }
        match self.outline.color {
            ColorSpec::Rgba(c) => c,
            ColorSpec::Accent => self.effective_text_color(),
            ColorSpec::Auto => derive_outline(self.effective_text_color()),
        }
    }

    pub fn effective_background_color(&self) -> Rgba {
        if let Some(accent) = self.accent {
            return derive_background(accent);
        }
        if let Some(preset) = self.active_theme() {
            return preset.background;
        }
        match self.background.color {
            ColorSpec::Rgba(c) => c,
            ColorSpec::Accent => self.effective_text_color(),
            ColorSpec::Auto => derive_background(self.effective_text_color()),
        }
    }

    pub fn effective_progress_color(&self) -> Rgba {
        let fallback = self.effective_text_color();
        self.progress.color.resolve(self.accent, fallback)
    }

    pub fn effective_progress_background(&self) -> Rgba {
        let fallback = self.effective_text_color();
        match self.progress.background {
            ColorSpec::Rgba(c) => c,
            ColorSpec::Accent => self.accent.unwrap_or(fallback),
            ColorSpec::Auto => derive_background(self.accent.unwrap_or(fallback)),
        }
    }

    /// Fold the active theme and accent into explicit custom colors.
    pub fn materialize_colors(&mut self) {
        let text = self.effective_text_color();
        let outline = self.effective_outline_color();
        let background = self.effective_background_color();
        let progress_color = self.effective_progress_color();
        let progress_background = self.effective_progress_background();
        self.text_color = ColorSpec::Rgba(text);
        self.outline.color = ColorSpec::Rgba(outline);
        self.background.color = ColorSpec::Rgba(background);
        self.progress.color = ColorSpec::Rgba(progress_color);
        self.progress.background = ColorSpec::Rgba(progress_background);
        self.accent = None;
        self.theme = "custom".to_string();
    }

    pub fn padding_x(&self) -> i32 {
        if self.background.enabled {
            self.background.padding_x
        } else {
            0
        }
    }

    pub fn padding_y(&self) -> i32 {
        if self.background.enabled {
            self.background.padding_y
        } else {
            0
        }
    }

    pub fn outline_px(&self) -> i32 {
        if self.outline.enabled {
            self.outline.thickness
        } else {
            0
        }
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        let mut text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        text.push('\n');
        Ok(text)
    }

    pub fn save_atomic(&self, path: &Path) -> Result<String, String> {
        let text = self.to_json_pretty()?;
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        let mut tmp = path.as_os_str().to_os_string();
        tmp.push(format!(".tmp.{}", std::process::id()));
        let tmp = PathBuf::from(tmp);
        if let Err(e) = std::fs::write(&tmp, &text) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        Ok(text)
    }
}

pub fn default_config_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("APPDATA") {
            return PathBuf::from(dir).join("deltatune").join("Settings.json");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile)
                .join(".config")
                .join("deltatune")
                .join("Settings.json");
        }
        PathBuf::from("Settings.json")
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
            PathBuf::from(dir).join("deltatune").join("Settings.json")
        } else if let Some(home) = std::env::var_os("HOME") {
            PathBuf::from(home)
                .join(".local/share/deltatune")
                .join("Settings.json")
        } else {
            PathBuf::from("Settings.json")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!(parse_color("#fff").unwrap(), Rgba::WHITE);
        assert_eq!(
            parse_color("red").unwrap(),
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            }
        );
        assert_eq!(parse_color("transparent").unwrap().a, 0);
        assert_eq!(
            parse_color("#0E1012FF").unwrap(),
            Rgba {
                r: 14,
                g: 16,
                b: 18,
                a: 255
            }
        );
        assert!(parse_color("nonsense").is_err());
    }

    #[test]
    fn theme_and_accent_resolution() {
        let mut s = Settings {
            theme: "dracula".into(),
            ..Settings::default()
        };
        assert_eq!(
            s.effective_text_color(),
            theme::find("dracula").unwrap().text
        );
        s.accent = Some(Rgba {
            r: 255,
            g: 0,
            b: 128,
            a: 255,
        });
        assert_eq!(s.effective_text_color().r, 255);
        assert_eq!(s.effective_text_color().g, 0);
        s.materialize_colors();
        assert_eq!(s.theme, "custom");
        assert!(s.accent.is_none());
        assert_eq!(
            s.text_color,
            ColorSpec::Rgba(Rgba {
                r: 255,
                g: 0,
                b: 128,
                a: 255
            })
        );
    }

    #[test]
    fn settings_round_trip() {
        let s = Settings {
            theme: "solitude".into(),
            accent: Some(Rgba {
                r: 1,
                g: 2,
                b: 3,
                a: 255,
            }),
            show_playback_status: true,
            hide_automatically: None,
            format: "{player}: {title}".into(),
            ..Settings::default()
        };
        let json = s.to_json_pretty().unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.theme, "solitude");
        assert_eq!(back.accent, s.accent);
        assert_eq!(back.hide_automatically, None);
        assert_eq!(back.format, "{player}: {title}");
    }

    #[test]
    fn tray_icon_defaults_true_when_missing() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.tray_icon);
        assert!(Settings::default().tray_icon);
        let s: Settings = serde_json::from_str(r#"{"Theme":"dracula"}"#).unwrap();
        assert!(s.tray_icon);
    }

    #[test]
    fn tray_icon_false_round_trips_save_load() {
        let dir = std::env::temp_dir().join(format!("deltatune-tray-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Settings.json");
        let s = Settings {
            tray_icon: false,
            ..Settings::default()
        };
        let json = s.to_json_pretty().unwrap();
        assert!(json.contains("\"TrayIcon\": false"), "{json}");
        s.save_atomic(&path).unwrap();
        let (back, _) = Settings::load(&path).unwrap();
        assert!(!back.tray_icon);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
