use crate::config::{parse_color, Rgba, Settings, Vec2};
use crate::theme;
use std::path::PathBuf;

#[derive(Clone, Debug)]
enum Override {
    Position(Vec2),
    PositionX(f32),
    PositionY(f32),
    Offset(Vec2),
    OffsetX(f32),
    OffsetY(f32),
    Screen(String),
    Scale(i32),
    Theme(String),
    Accent(Option<Rgba>),
    TextColor(Rgba),
    Outline(Rgba),
    NoOutline,
    OutlineThickness(i32),
    Background(Rgba),
    NoBackground,
    Radius(i32),
    Padding(i32),
    PaddingX(i32),
    PaddingY(i32),
    Opacity(f64),
    Artist(bool),
    Status(bool),
    HideAfter(Option<f32>),
    Format(String),
    Appear(f32),
    Disappear(f32),
    Delay(f32),
    Slide(f32),
    Prefer(Vec<String>),
    Ignore(Vec<String>),
}

impl Override {
    fn is_paint(&self) -> bool {
        matches!(
            self,
            Override::TextColor(_) | Override::Outline(_) | Override::Background(_)
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Cli {
    pub config: Option<PathBuf>,
    pub list_players: bool,
    pub list_themes: bool,
    pub set_only: bool,
    pub save: bool,
    pub help: bool,
    pub version: bool,
    pub all_screens: bool,
    overrides: Vec<Override>,
}

impl Cli {
    pub fn apply_overrides(&self, settings: &mut Settings) {
        let has_paint = self.overrides.iter().any(Override::is_paint);
        let has_accent = self.overrides.iter().any(|o| matches!(o, Override::Accent(_)));
        let mut has_theme = false;

        // Structural/non-color overrides first, except theme and paint.
        for o in &self.overrides {
            match o {
                Override::Theme(name) => {
                    has_theme = true;
                    settings.theme = name.clone();
                }
                Override::Accent(_) | Override::TextColor(_) | Override::Outline(_)
                | Override::Background(_) => {}
                _ => apply_one(settings, o),
            }
        }

        // A theme chosen on the command line shows its own colors unless an
        // accent is also given on the command line.
        if has_theme && !has_accent {
            settings.accent = None;
        }

        // Explicit paint overrides on top of a theme start from that theme's
        // colors rather than stale custom colors in the config file.
        if has_paint && settings.active_theme().is_some() {
            settings.materialize_colors();
        }

        // Accent first, then explicit paint options (outline/background).
        for o in &self.overrides {
            if matches!(o, Override::Accent(_)) {
                apply_one(settings, o);
            }
        }
        for o in &self.overrides {
            if o.is_paint() {
                apply_one(settings, o);
            }
        }
        settings.normalize();
    }
}

fn apply_one(settings: &mut Settings, o: &Override) {
    match o {
        Override::Position(v) => settings.position = *v,
        Override::PositionX(x) => settings.position.x = *x,
        Override::PositionY(y) => settings.position.y = *y,
        Override::Offset(v) => settings.offset = *v,
        Override::OffsetX(x) => settings.offset.x = *x,
        Override::OffsetY(y) => settings.offset.y = *y,
        Override::Screen(name) => settings.screen_name = name.clone(),
        Override::Scale(n) => settings.scale_factor = *n,
        Override::Theme(name) => settings.theme = name.clone(),
        Override::Accent(color) => settings.accent = *color,
        Override::TextColor(c) => settings.text_color = crate::config::ColorSpec::Rgba(*c),
        Override::Outline(c) => {
            settings.outline.enabled = true;
            settings.outline.color = crate::config::ColorSpec::Rgba(*c);
        }
        Override::NoOutline => settings.outline.enabled = false,
        Override::OutlineThickness(n) => settings.outline.thickness = *n,
        Override::Background(c) => {
            settings.background.enabled = true;
            settings.background.color = crate::config::ColorSpec::Rgba(*c);
        }
        Override::NoBackground => settings.background.enabled = false,
        Override::Radius(n) => settings.background.corner_radius = *n,
        Override::Padding(n) => {
            settings.background.padding_x = *n;
            settings.background.padding_y = *n;
        }
        Override::PaddingX(n) => settings.background.padding_x = *n,
        Override::PaddingY(n) => settings.background.padding_y = *n,
        Override::Opacity(f) => settings.window_opacity = *f,
        Override::Artist(v) => settings.show_artist_name = *v,
        Override::Status(v) => settings.show_playback_status = *v,
        Override::HideAfter(v) => settings.hide_automatically = *v,
        Override::Format(s) => settings.format = s.clone(),
        Override::Appear(f) => settings.animation.appear_duration = *f,
        Override::Disappear(f) => settings.animation.disappear_duration = *f,
        Override::Delay(f) => settings.animation.delay_duration = *f,
        Override::Slide(f) => settings.animation.slide_distance = *f,
        Override::Prefer(v) => settings.preferred_players = v.clone(),
        Override::Ignore(v) => settings.ignore_players = v.clone(),
    }
}

fn parse_f32(text: &str) -> Result<f32, String> {
    text.trim()
        .parse::<f32>()
        .map_err(|_| format!("invalid number '{text}'"))
}

fn parse_f64(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .map_err(|_| format!("invalid number '{text}'"))
}

fn parse_i32(text: &str) -> Result<i32, String> {
    text.trim()
        .parse::<i32>()
        .map_err(|_| format!("invalid integer '{text}'"))
}

fn parse_vec2(text: &str) -> Result<Vec2, String> {
    let mut parts = text.split(',');
    let x = parts
        .next()
        .ok_or_else(|| format!("invalid vector '{text}', expected X,Y"))?;
    let y = parts
        .next()
        .ok_or_else(|| format!("invalid vector '{text}', expected X,Y"))?;
    if parts.next().is_some() {
        return Err(format!("invalid vector '{text}', expected X,Y"));
    }
    Ok(Vec2 { x: parse_f32(x)?, y: parse_f32(y)? })
}

fn parse_list(text: &str) -> Vec<String> {
    text.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_preset(name: &str) -> Result<Vec2, String> {
    let lower = name.trim().to_ascii_lowercase();
    let pos = match lower.as_str() {
        "topleft" | "top-left" => (0.025, 0.025),
        "topright" | "top-right" => (0.975, 0.025),
        "bottomleft" | "bottom-left" => (0.025, 0.975),
        "bottomright" | "bottom-right" => (0.975, 0.975),
        "chapter1" | "original" => (0.96, 0.22),
        "chapter5" => (0.975, 0.7),
        _ => {
            return Err(format!(
                "unknown preset '{name}' (use topleft, topright, bottomleft, bottomright, chapter1, chapter5)"
            ))
        }
    };
    Ok(Vec2 { x: pos.0, y: pos.1 })
}

fn parse_accent(text: &str) -> Result<Option<Rgba>, String> {
    let t = text.trim();
    if t.is_empty() || ["none", "off", "clear"].iter().any(|v| t.eq_ignore_ascii_case(v)) {
        Ok(None)
    } else {
        parse_color(t).map(Some)
    }
}

impl Cli {
    pub fn parse() -> Result<Cli, String> {
        Self::parse_from(std::env::args().skip(1))
    }

    pub fn parse_from<I>(args: I) -> Result<Cli, String>
    where
        I: IntoIterator<Item = String>,
    {
        let mut cli = Cli::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut next = |name: &str| -> Result<String, String> {
                args.next().ok_or_else(|| format!("missing value for {name}"))
            };
            match arg.as_str() {
                "-h" | "--help" => cli.help = true,
                "-V" | "--version" => cli.version = true,
                "--list-players" => cli.list_players = true,
                "--list-themes" => cli.list_themes = true,
                "--set" => cli.set_only = true,
                "--save" => cli.save = true,
                "--all-screens" => cli.all_screens = true,
                "-c" | "--config" => cli.config = Some(PathBuf::from(next(&arg)?)),
                "--preset" => {
                    let v = parse_preset(&next(&arg)?)?;
                    cli.overrides.push(Override::Position(v));
                }
                "--position" => {
                    let v = parse_vec2(&next(&arg)?)?;
                    cli.overrides.push(Override::Position(v));
                }
                "--position-x" => {
                    let v = parse_f32(&next(&arg)?)?;
                    cli.overrides.push(Override::PositionX(v));
                }
                "--position-y" => {
                    let v = parse_f32(&next(&arg)?)?;
                    cli.overrides.push(Override::PositionY(v));
                }
                "--offset" => {
                    let v = parse_vec2(&next(&arg)?)?;
                    cli.overrides.push(Override::Offset(v));
                }
                "--offset-x" => {
                    let v = parse_f32(&next(&arg)?)?;
                    cli.overrides.push(Override::OffsetX(v));
                }
                "--offset-y" => {
                    let v = parse_f32(&next(&arg)?)?;
                    cli.overrides.push(Override::OffsetY(v));
                }
                "--screen" => cli.overrides.push(Override::Screen(next(&arg)?)),
                "--scale" => cli.overrides.push(Override::Scale(parse_i32(&next(&arg)?)?)),
                "--theme" => {
                    let raw = next(&arg)?;
                    let name = if raw.trim().is_empty() || raw.eq_ignore_ascii_case("custom") {
                        "custom".to_string()
                    } else if let Some(t) = theme::find(&raw) {
                        t.name.to_string()
                    } else {
                        return Err(format!(
                            "unknown theme '{raw}' (use --list-themes, or 'custom')"
                        ));
                    };
                    cli.overrides.push(Override::Theme(name));
                }
                "--accent" => cli.overrides.push(Override::Accent(parse_accent(&next(&arg)?)?)),
                "--no-accent" => cli.overrides.push(Override::Accent(None)),
                "--color" | "--text-color" => {
                    cli.overrides.push(Override::TextColor(parse_color(&next(&arg)?)?))
                }
                "--outline" => {
                    cli.overrides.push(Override::Outline(parse_color(&next(&arg)?)?))
                }
                "--no-outline" => cli.overrides.push(Override::NoOutline),
                "--outline-thickness" => {
                    cli.overrides.push(Override::OutlineThickness(parse_i32(&next(&arg)?)?))
                }
                "--background" => {
                    cli.overrides.push(Override::Background(parse_color(&next(&arg)?)?))
                }
                "--no-background" => cli.overrides.push(Override::NoBackground),
                "--radius" => cli.overrides.push(Override::Radius(parse_i32(&next(&arg)?)?)),
                "--padding" => cli.overrides.push(Override::Padding(parse_i32(&next(&arg)?)?)),
                "--padding-x" => cli.overrides.push(Override::PaddingX(parse_i32(&next(&arg)?)?)),
                "--padding-y" => cli.overrides.push(Override::PaddingY(parse_i32(&next(&arg)?)?)),
                "--opacity" => cli.overrides.push(Override::Opacity(parse_f64(&next(&arg)?)?)),
                "--artist" => cli.overrides.push(Override::Artist(true)),
                "--no-artist" => cli.overrides.push(Override::Artist(false)),
                "--status" | "--playback-status" => cli.overrides.push(Override::Status(true)),
                "--no-status" => cli.overrides.push(Override::Status(false)),
                "--hide-after" => {
                    let raw = next(&arg)?;
                    let value = if raw.eq_ignore_ascii_case("never") {
                        None
                    } else {
                        Some(parse_f32(&raw)?)
                    };
                    cli.overrides.push(Override::HideAfter(value));
                }
                "--format" => cli.overrides.push(Override::Format(next(&arg)?)),
                "--appear" => cli.overrides.push(Override::Appear(parse_f32(&next(&arg)?)?)),
                "--disappear" => {
                    cli.overrides.push(Override::Disappear(parse_f32(&next(&arg)?)?))
                }
                "--delay" => cli.overrides.push(Override::Delay(parse_f32(&next(&arg)?)?)),
                "--slide" => cli.overrides.push(Override::Slide(parse_f32(&next(&arg)?)?)),
                "--prefer" => cli.overrides.push(Override::Prefer(parse_list(&next(&arg)?))),
                "--ignore" => cli.overrides.push(Override::Ignore(parse_list(&next(&arg)?))),
                _ => return Err(format!("unknown option '{arg}' (try --help)")),
            }
        }
        Ok(cli)
    }
}

pub fn print_help() {
    println!(
        "deltatune {} — event-driven MPRIS now-playing overlay for wlr-layer-shell\n\n\
Usage: deltatune [options]\n\n\
Position:\n  \
  --preset NAME            topleft, topright, bottomleft, bottomright, chapter1, chapter5\n  \
  --position X,Y           fractional position (0-1) across/along the screen\n  \
  --position-x X           fractional X only\n  \
  --position-y Y           fractional Y only\n  \
  --offset X,Y             extra pixel offset (e.g. -10,20)\n  \
  --offset-x N             extra horizontal pixel offset\n  \
  --offset-y N             extra vertical pixel offset\n  \
  --screen NAME            monitor to show on (e.g. eDP-1); empty means all outputs\n\n\
Themes and accents (hot-reload while running with --set):\n  \
  --theme NAME|custom      built-in color theme (see --list-themes)\n  \
  --accent COLOR|none      master accent override (hex or color name)\n  \
  --no-accent              clear the accent override\n  \
  --list-themes            list built-in themes and exit\n  \
  --set                    write option changes to the settings file and exit\n  \
                           (example: deltatune --accent orange --set)\n  \
  --save                   write option changes and then keep running\n\n\
Appearance:\n  \
  --scale N                text scale factor, 1-16 (default 2)\n  \
  --color HEX|NAME         text color (#RGB/#RGBA/#RRGGBB/#RRGGBBAA, name, or 'accent')\n  \
  --outline HEX|NAME       outline color\n  \
  --no-outline             disable outline\n  \
  --outline-thickness N    outline thickness in text pixels (0-8)\n  \
  --background HEX|NAME    enable background panel with color (alpha supported)\n  \
  --no-background          disable background panel\n  \
  --radius N               background corner radius\n  \
  --padding N              background padding on all sides\n  \
  --padding-x N            horizontal background padding\n  \
  --padding-y N            vertical background padding\n  \
  --opacity F              whole overlay opacity 0.05-1.0 (default 1)\n\n\
Behavior:\n  \
  --artist / --no-artist   show/hide artist name\n  \
  --status / --no-status   show/hide playback status icon\n  \
  --hide-after SEC|never   hide automatically after N seconds\n  \
  --format TEMPLATE        text template: {{title}}, {{artist}}, {{album}}, {{player}},\n  \
                           {{status}}, {{statusIcon}}\n  \
  --appear F               appear animation duration (seconds)\n  \
  --disappear F            disappear animation duration (seconds)\n  \
  --delay F                delay before appear animation starts\n  \
  --slide F                slide-in distance in pixels\n  \
  --prefer LIST            comma-separated preferred MPRIS players\n  \
  --ignore LIST            comma-separated MPRIS players to ignore\n\n\
Other:\n  \
  --config PATH            use a different settings file\n  \
  --list-players           list active MPRIS players and exit\n  \
  --all-screens            accepted for compatibility (all outputs by default)\n  \
  -h, --help               show this help\n  \
  -V, --version            show version\n\n\
Signals: SIGUSR1 reloads the settings file, SIGUSR2 toggles the overlay.",
        env!("CARGO_PKG_VERSION")
    );
}

pub fn print_themes() {
    println!("custom                 explicit TextColor / Outline / Background colors");
    for t in theme::THEMES {
        println!("{:<22} {}", t.name, t.description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ColorSpec;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn theme_and_accent_flags() {
        let cli = Cli::parse_from(args(&[
            "--theme", "dracula", "--accent", "orange", "--scale", "4", "--status",
        ]))
        .unwrap();
        let mut s = Settings::default();
        cli.apply_overrides(&mut s);
        assert_eq!(s.theme, "dracula");
        assert_eq!(s.accent, Some(parse_color("orange").unwrap()));
        assert_eq!(s.scale_factor, 4);
        assert!(s.show_playback_status);
        assert_eq!(
            s.effective_text_color(),
            parse_color("orange").unwrap()
        );
        assert_eq!(
            s.effective_outline_color(),
            theme::find("dracula").unwrap().outline
        );
    }

    #[test]
    fn theme_switch_without_accent_clears_old_accent() {
        let mut s = Settings {
            theme: "dracula".into(),
            accent: Some(parse_color("red").unwrap()),
            ..Settings::default()
        };
        let cli = Cli::parse_from(args(&["--theme", "gruvbox"])).unwrap();
        cli.apply_overrides(&mut s);
        assert_eq!(s.theme, "gruvbox");
        assert!(s.accent.is_none());
        assert_eq!(
            s.effective_text_color(),
            theme::find("gruvbox").unwrap().text
        );
    }

    #[test]
    fn explicit_color_on_theme_materializes_theme() {
        let mut s = Settings { theme: "dracula".into(), ..Settings::default() };
        let cli = Cli::parse_from(args(&[
            "--color", "red", "--background", "#112233CC", "--no-outline",
        ]))
        .unwrap();
        cli.apply_overrides(&mut s);
        assert_eq!(s.theme, "custom");
        assert_eq!(s.effective_text_color(), parse_color("red").unwrap());
        assert_eq!(s.effective_background_color().a, 0xCC);
        assert!(!s.outline.enabled);
        assert_eq!(s.text_color, ColorSpec::Rgba(parse_color("red").unwrap()));
    }

    #[test]
    fn presets_and_hide_after_never() {
        let cli = Cli::parse_from(args(&[
            "--preset", "bottom-right", "--hide-after", "never", "--offset", "-16,4",
        ]))
        .unwrap();
        let mut s = Settings::default();
        cli.apply_overrides(&mut s);
        assert_eq!(s.position.x, 0.975);
        assert_eq!(s.position.y, 0.975);
        assert_eq!(s.offset.x, -16.0);
        assert_eq!(s.offset.y, 4.0);
        assert_eq!(s.hide_automatically, None);
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Cli::parse_from(args(&["--theme", "nope"])).is_err());
        assert!(Cli::parse_from(args(&["--preset", "nowhere"])).is_err());
        assert!(Cli::parse_from(args(&["--scale", "big"])).is_err());
        assert!(Cli::parse_from(args(&["--unknown"])).is_err());
    }
}
