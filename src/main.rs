mod cli;
mod config;
mod control;
mod display;
mod font;
mod mpris;
mod render;
mod theme;

use cli::{Action, Cli};
use config::{default_config_path, Settings};
use display::{Display, MediaInfo, PlaybackStatus};
use font::Fonts;
use render::LayoutSize;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::reexports::calloop::channel::{channel, Event as ChannelEvent};
use smithay_client_toolkit::reexports::calloop::generic::Generic;
use smithay_client_toolkit::reexports::calloop::signals::{Signal, Signals};
use smithay_client_toolkit::reexports::calloop::{EventLoop, Interest, Mode, PostAction};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::wl_output::{self, Transform};
use smithay_client_toolkit::reexports::client::protocol::{wl_region, wl_shm, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, Dispatch, Proxy, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{self, WpFractionalScaleV1};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState, SimpleGlobal};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    delegate_simple, registry_handlers,
};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn load_settings_file(path: &Path) -> Result<(Settings, String), String> {
    if !path.exists() {
        return Ok((Settings::default(), String::new()));
    }
    Settings::load(path)
}

fn load_config_for_action(cli: &Cli) -> Result<(Settings, PathBuf), String> {
    let path = cli.config.clone().unwrap_or_else(default_config_path);
    let (mut settings, _) =
        load_settings_file(&path).map_err(|e| format!("failed to load {}: {e}", path.display()))?;
    cli.apply_overrides(&mut settings);
    Ok((settings, path))
}

fn join_list(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".to_string()
    } else {
        items.join(", ")
    }
}

fn print_show(settings: &Settings, path: &Path) {
    println!(
        "Config: {} ({})",
        path.display(),
        if path.exists() {
            "loaded"
        } else {
            "missing, using defaults"
        }
    );
    let theme_name = if settings.theme.trim().is_empty() {
        "default"
    } else {
        settings.theme.trim()
    };
    if theme::is_stylix(&settings.theme) {
        if settings.stylix_palette.is_some() {
            println!("Theme: {theme_name} (stylix palette found)");
        } else {
            println!("Theme: {theme_name} (stylix palette not found, falling back to solitude)");
        }
    } else {
        println!("Theme: {theme_name}");
    }
    match settings.accent {
        Some(c) => println!("Accent: {}", c.to_hex()),
        None => println!("Accent: none"),
    }
    println!(
        "TextColor: {} (effective {})",
        settings.text_color,
        settings.effective_text_color().to_hex()
    );
    println!(
        "Outline.Color: {} (effective {})",
        settings.outline.color,
        settings.effective_outline_color().to_hex()
    );
    println!(
        "Background.Color: {} (effective {})",
        settings.background.color,
        settings.effective_background_color().to_hex()
    );
    println!(
        "Progress.Color: {} (effective {})",
        settings.progress.color,
        settings.effective_progress_color().to_hex()
    );
    println!(
        "Progress.Background: {} (effective {})",
        settings.progress.background,
        settings.effective_progress_background().to_hex()
    );
    println!("ScaleFactor: {}", settings.scale_factor);
    println!(
        "Position: {:.4},{:.4}",
        settings.position.x, settings.position.y
    );
    println!("Offset: {:.1},{:.1}", settings.offset.x, settings.offset.y);
    println!(
        "ScreenName: {}",
        if settings.screen_name.is_empty() {
            "(all outputs)".to_string()
        } else {
            settings.screen_name.clone()
        }
    );
    if settings.max_width > 0.0 {
        println!("MaxWidth: {:.2}", settings.max_width);
    } else {
        println!("MaxWidth: off");
    }
    println!("ShowArtistName: {}", settings.show_artist_name);
    println!("ShowPlaybackStatus: {}", settings.show_playback_status);
    match settings.hide_automatically {
        Some(secs) => println!("HideAutomatically: {secs} s"),
        None => println!("HideAutomatically: never"),
    }
    println!("WindowOpacity: {:.2}", settings.window_opacity);
    println!(
        "Outline: {}, thickness {} px",
        if settings.outline.enabled {
            "enabled"
        } else {
            "disabled"
        },
        settings.outline.thickness
    );
    println!(
        "Background: {}, radius {}, padding {}x{}",
        if settings.background.enabled {
            "enabled"
        } else {
            "disabled"
        },
        settings.background.corner_radius,
        settings.background.padding_x,
        settings.background.padding_y
    );
    println!(
        "Animation: appear {}s, disappear {}s, delay {}s, slide {} px",
        settings.animation.appear_duration,
        settings.animation.disappear_duration,
        settings.animation.delay_duration,
        settings.animation.slide_distance
    );
    println!(
        "Progress: {}, height {}, gap {}",
        if settings.progress.enabled {
            "enabled"
        } else {
            "disabled"
        },
        settings.progress.height,
        settings.progress.gap
    );
    println!(
        "Marquee: {}, speed {}, gap {}, pause {}s",
        if settings.marquee.enabled {
            "enabled"
        } else {
            "disabled"
        },
        settings.marquee.speed,
        settings.marquee.gap,
        settings.marquee.pause
    );
    println!(
        "Format: {}",
        if settings.format.trim().is_empty() {
            "(default)"
        } else {
            settings.format.trim()
        }
    );
    println!(
        "PreferredPlayers: {}",
        join_list(&settings.preferred_players)
    );
    println!("IgnorePlayers: {}", join_list(&settings.ignore_players));
}

fn sample_media() -> MediaInfo {
    MediaInfo {
        title: "Song Title".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        player: "spotify".into(),
        status: PlaybackStatus::Playing,
        duration_us: Some(210_000_000),
        position_us: 75_000_000,
        playback_rate: 1.0,
    }
}

fn run_preview(cli: &Cli) -> Result<(), String> {
    let (settings, _) = load_config_for_action(cli)?;
    let prefs = mpris::PlayerPrefs {
        preferred: settings.preferred_players.clone(),
        ignore: settings.ignore_players.clone(),
    };
    let media = match mpris::current_media(&prefs) {
        Ok(Some(media)) => media,
        Ok(None) => sample_media(),
        Err(e) => {
            eprintln!("deltatune: {e}; using sample metadata");
            sample_media()
        }
    };
    println!("{}", display::format_media(&media, &settings));
    Ok(())
}

fn run_doctor(cli: &Cli) -> i32 {
    let mut failed = false;
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);
    let mut settings = Settings::default();
    if !config_path.exists() {
        println!(
            "[ok] config: {} missing, using defaults",
            config_path.display()
        );
        cli.apply_overrides(&mut settings);
    } else {
        match Settings::load(&config_path) {
            Ok((mut loaded, _)) => {
                println!("[ok] config: {} loaded", config_path.display());
                cli.apply_overrides(&mut loaded);
                settings = loaded;
            }
            Err(e) => {
                println!(
                    "[fail] config: {} does not parse: {e}",
                    config_path.display()
                );
                failed = true;
                cli.apply_overrides(&mut settings);
            }
        }
    }

    match Fonts::load() {
        Ok(_) => println!("[ok] fonts: loaded"),
        Err(e) => {
            println!("[fail] fonts: {e}");
            failed = true;
        }
    }

    if theme::is_stylix(&settings.theme) {
        if settings.stylix_palette.is_some() {
            let location = theme::stylix_palette_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(unknown path)".to_string());
            println!("[ok] stylix palette: found at {location}");
        } else {
            println!("[warn] stylix palette: not found, falling back to solitude");
        }
    }

    match Connection::connect_to_env() {
        Ok(conn) => {
            println!("[ok] Wayland: connected");
            match registry_queue_init::<App>(&conn) {
                Ok((globals, _queue)) => {
                    let list = globals.contents().clone_list();
                    for iface in ["wl_compositor", "wl_shm", "zwlr_layer_shell_v1"] {
                        if list.iter().any(|g| g.interface == iface) {
                            println!("[ok] Wayland {iface}: present");
                        } else {
                            println!("[fail] Wayland {iface}: missing");
                            failed = true;
                        }
                    }
                    let outputs = list.iter().filter(|g| g.interface == "wl_output").count();
                    if outputs > 0 {
                        println!("[ok] wl_output: {outputs} present");
                    } else {
                        println!("[warn] wl_output: no outputs advertised");
                    }
                }
                Err(e) => {
                    println!("[fail] Wayland registry: {e}");
                    failed = true;
                }
            }
        }
        Err(e) => {
            println!("[fail] Wayland: cannot connect: {e}");
            failed = true;
        }
    }

    match mpris::list_players() {
        Ok(players) => {
            if players.is_empty() {
                println!("[warn] session D-Bus: connected, no MPRIS players");
            } else {
                println!(
                    "[ok] session D-Bus: connected, MPRIS players: {}",
                    players.join(", ")
                );
            }
        }
        Err(e) => {
            println!("[fail] session D-Bus: {e}");
            failed = true;
        }
    }

    if failed {
        1
    } else {
        0
    }
}

fn run_control(cli: &Cli) -> i32 {
    let path = control::pidfile_path();
    let (kind, action) = if cli.toggle {
        (control::RunningSignal::Toggle, "toggled overlay in")
    } else {
        (control::RunningSignal::Reload, "reloaded settings in")
    };
    match control::signal_running(&path, kind) {
        Ok(pid) => {
            println!("deltatune: {action} running instance (pid {pid})");
            0
        }
        Err(e) => {
            eprintln!("deltatune: {e}");
            1
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    size: (u32, u32),
    buffer_scale: i32,
    anchor: Anchor,
    margins: (i32, i32, i32, i32),
}

struct SurfaceSlot {
    output: wl_output::WlOutput,
    layer: Option<LayerSurface>,
    layout: Option<Layout>,
    buffer_scale: i32,
    output_scale: i32,
    configured_size: Option<(u32, u32)>,
    awaiting_configure: bool,
    dirty: bool,
    fractional_scale: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    /// Preferred fractional scale from `wp_fractional_scale_v1.preferred_scale`, in 120ths.
    fractional_scale_120: Option<u32>,
}

impl SurfaceSlot {
    fn destroy_protocol_objects(&mut self) {
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        if let Some(fractional_scale) = self.fractional_scale.take() {
            fractional_scale.destroy();
        }
        self.fractional_scale_120 = None;
    }

    fn uses_viewport(&self) -> bool {
        self.viewport.is_some() && self.fractional_scale.is_some()
    }

    fn effective_buffer_scale(&self) -> i32 {
        if self.uses_viewport() {
            1
        } else if let Some(preferred) = self.fractional_scale_120.filter(|s| *s > 0) {
            preferred.div_ceil(120).max(1) as i32
        } else {
            self.output_scale.max(1)
        }
    }

    fn effective_render_scale(&self) -> f64 {
        if self.uses_viewport() {
            self.fractional_scale_120
                .filter(|s| *s > 0)
                .map(|s| s as f64 / 120.0)
                .unwrap_or(self.output_scale.max(1) as f64)
        } else {
            self.buffer_scale.max(1) as f64
        }
    }
}

impl Drop for SurfaceSlot {
    fn drop(&mut self) {
        self.destroy_protocol_objects();
    }
}

struct App {
    registry_state: RegistryState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    output_state: OutputState,
    fractional_scale_manager: Option<SimpleGlobal<WpFractionalScaleManagerV1, 1>>,
    viewporter: Option<SimpleGlobal<WpViewporter, 1>>,
    pool: SlotPool,
    qh: QueueHandle<App>,
    surfaces: HashMap<String, SurfaceSlot>,
    settings: Settings,
    cli: Cli,
    fonts: Fonts,
    display: Display,
    prefs: Arc<std::sync::Mutex<mpris::PlayerPrefs>>,
    prefs_tx: async_channel::Sender<()>,
    mpris_cmd_tx: async_channel::Sender<mpris::WorkerCmd>,
    next_progress_at: Option<Instant>,
    config_path: PathBuf,
    config_name: std::ffi::OsString,
    config_raw: String,
    last_bad_raw: Option<String>,
    inotify_fd: Option<RawFd>,
    timer_fd: RawFd,
    last_advance: Instant,
    dirty: bool,
    quit: bool,
}

fn output_logical_size(info: &OutputInfo) -> Option<(i32, i32)> {
    if let Some((w, h)) = info.logical_size {
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    let mode = info
        .modes
        .iter()
        .find(|m| m.current)
        .or_else(|| info.modes.first())?;
    let scale = info.scale_factor.max(1);
    let (mw, mh) = mode.dimensions;
    let (w, h) = match info.transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => (mh, mw),
        _ => (mw, mh),
    };
    Some(((w / scale).max(1), (h / scale).max(1)))
}

fn compute_layout(
    settings: &Settings,
    logical_w: i32,
    logical_h: i32,
    desired: LayoutSize,
    buffer_scale: i32,
) -> Layout {
    let pos = settings.position;
    let off = settings.offset;
    let mut anchor = Anchor::empty();
    let mut margins = (0i32, 0i32, 0i32, 0i32); // top, right, bottom, left
    if pos.x > 0.5 {
        anchor |= Anchor::RIGHT;
        let right_edge = (logical_w as f32 * pos.x + off.x).round() as i32;
        margins.1 = logical_w - right_edge;
    } else {
        anchor |= Anchor::LEFT;
        margins.3 = (logical_w as f32 * pos.x + off.x).round() as i32;
    }
    if pos.y > 0.5 {
        anchor |= Anchor::BOTTOM;
        let bottom_edge = (logical_h as f32 * pos.y + off.y).round() as i32;
        margins.2 = logical_h - bottom_edge;
    } else {
        anchor |= Anchor::TOP;
        margins.0 = (logical_h as f32 * pos.y + off.y).round() as i32;
    }
    Layout {
        size: (desired.width, desired.height),
        buffer_scale: buffer_scale.max(1),
        anchor,
        margins,
    }
}

fn make_inotify(path: &Path) -> Option<(OwnedFd, RawFd)> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let _ = std::fs::create_dir_all(dir);
    let cdir = CString::new(dir.as_os_str().as_bytes()).ok()?;
    unsafe {
        let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
        if fd < 0 {
            return None;
        }
        let mask = libc::IN_CLOSE_WRITE
            | libc::IN_MOVED_TO
            | libc::IN_CREATE
            | libc::IN_MODIFY
            | libc::IN_ATTRIB
            | libc::IN_DELETE
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF;
        let wd = libc::inotify_add_watch(fd, cdir.as_ptr(), mask);
        if wd < 0 {
            libc::close(fd);
            return None;
        }
        // Also watch the Stylix palette so `Theme: "stylix"` recolors live.
        if let Some(palette) = theme::stylix_palette_path() {
            if let Some(parent) = palette.parent() {
                if parent.exists() {
                    if let Ok(cparent) = CString::new(parent.as_os_str().as_bytes()) {
                        libc::inotify_add_watch(fd, cparent.as_ptr(), mask);
                    }
                }
            }
        }
        let owned = OwnedFd::from_raw_fd(fd);
        Some((owned, fd))
    }
}

fn make_timerfd() -> io::Result<(OwnedFd, RawFd)> {
    unsafe {
        let fd = libc::timerfd_create(
            libc::CLOCK_MONOTONIC,
            libc::TFD_NONBLOCK | libc::TFD_CLOEXEC,
        );
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok((OwnedFd::from_raw_fd(fd), fd))
        }
    }
}

fn set_timerfd(fd: RawFd, seconds: Option<f64>) {
    unsafe {
        let spec = match seconds {
            None => libc::itimerspec {
                it_interval: libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
                it_value: libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
            },
            Some(secs) => {
                let ns = (secs.max(0.000001) * 1e9).ceil() as i64;
                libc::itimerspec {
                    it_interval: libc::timespec {
                        tv_sec: 0,
                        tv_nsec: 0,
                    },
                    it_value: libc::timespec {
                        tv_sec: ns / 1_000_000_000,
                        tv_nsec: ns % 1_000_000_000,
                    },
                }
            }
        };
        libc::timerfd_settime(fd, 0, &spec, std::ptr::null_mut());
    }
}

impl App {
    fn advance_to(&mut self, now: Instant) {
        let dt = now
            .saturating_duration_since(self.last_advance)
            .as_secs_f64();
        self.last_advance = now;
        if dt > 0.0 && self.display.tick(dt, &self.settings) {
            self.dirty = true;
        }
    }

    fn on_mpris(&mut self, media: Option<MediaInfo>) {
        let now = Instant::now();
        self.advance_to(now);
        if self.display.on_media(media, &self.settings, &self.fonts) {
            self.dirty = true;
        }
        self.next_progress_at = if self.progress_wanted() {
            Some(now)
        } else {
            None
        };
    }

    fn on_progress(&mut self, info: mpris::ProgressInfo) {
        self.advance_to(Instant::now());
        if self.display.update_progress(
            &info.player,
            info.position_us,
            info.duration_us,
            info.playback_rate,
            &self.settings,
            &self.fonts,
        ) {
            self.dirty = true;
        }
    }

    fn progress_wanted(&self) -> bool {
        self.settings.progress.enabled
            && self.display.is_visible()
            && self
                .display
                .current
                .as_ref()
                .map(|m| m.status == PlaybackStatus::Playing)
                .unwrap_or(false)
    }

    fn maybe_request_progress(&mut self, now: Instant) {
        if !self.progress_wanted() {
            self.next_progress_at = None;
            return;
        }
        let due = self.next_progress_at.unwrap_or(now);
        if now >= due {
            let _ = self.mpris_cmd_tx.try_send(mpris::WorkerCmd::GetProgress);
            self.next_progress_at = Some(now + Duration::from_secs(1));
        }
    }

    fn reload_palette(&mut self) {
        let old = self.settings.stylix_palette;
        self.settings.refresh_stylix();
        if self.settings.stylix_palette != old {
            if self
                .display
                .refresh_for_settings(&self.settings, &self.fonts)
            {
                self.dirty = true;
            }
            self.dirty = true;
        }
    }

    fn push_prefs(&self) {
        {
            let mut prefs = self.prefs.lock().unwrap();
            prefs.preferred = self.settings.preferred_players.clone();
            prefs.ignore = self.settings.ignore_players.clone();
        }
        let _ = self.prefs_tx.try_send(());
    }

    fn reload_settings(&mut self) {
        let Ok(raw) = std::fs::read_to_string(&self.config_path) else {
            return;
        };
        if raw == self.config_raw {
            return;
        }
        match serde_json::from_str::<Settings>(&raw) {
            Ok(mut settings) => {
                settings.normalize();
                self.cli.apply_overrides(&mut settings);
                self.settings = settings;
                self.config_raw = raw;
                self.last_bad_raw = None;
                self.push_prefs();
                if self
                    .display
                    .refresh_for_settings(&self.settings, &self.fonts)
                {
                    self.dirty = true;
                }
                self.next_progress_at = if self.progress_wanted() {
                    Some(Instant::now())
                } else {
                    None
                };
                self.dirty = true;
            }
            Err(e) => {
                if self.last_bad_raw.as_deref() != Some(raw.as_str()) {
                    eprintln!("deltatune: ignoring invalid settings: {e}");
                    self.last_bad_raw = Some(raw);
                }
            }
        }
    }

    fn drain_inotify(&mut self) {
        let Some(fd) = self.inotify_fd else { return };
        let mut buf = [0u8; 4096];
        let mut relevant = false;
        let mut palette_relevant = false;
        loop {
            let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                break;
            }
            let mut off = 0usize;
            let n = n as usize;
            while off + 16 <= n {
                let len = u32::from_ne_bytes([
                    buf[off + 12],
                    buf[off + 13],
                    buf[off + 14],
                    buf[off + 15],
                ]) as usize;
                let name_start = off + 16;
                let name_end = (name_start + len).min(n);
                let raw_name = &buf[name_start..name_end];
                let nul = raw_name
                    .iter()
                    .position(|b| *b == 0)
                    .unwrap_or(raw_name.len());
                let name = std::ffi::OsStr::from_bytes(&raw_name[..nul]);
                if name.is_empty() || name == self.config_name {
                    relevant = true;
                }
                if name == std::ffi::OsStr::new("palette.json") {
                    palette_relevant = true;
                }
                off = name_start + len;
            }
        }
        if palette_relevant {
            self.advance_to(Instant::now());
            self.reload_palette();
        }
        if relevant {
            self.advance_to(Instant::now());
            self.reload_settings();
        }
    }

    fn toggle_visible(&mut self) {
        let now = Instant::now();
        self.advance_to(now);
        let _ = self.display.toggle_visible(&self.settings, &self.fonts);
        self.next_progress_at = if self.progress_wanted() {
            Some(now)
        } else {
            None
        };
        self.dirty = true;
    }

    fn handle_signal(&mut self, signal: Signal) {
        match signal {
            Signal::SIGUSR1 => {
                self.advance_to(Instant::now());
                self.config_raw.clear();
                self.reload_settings();
            }
            Signal::SIGUSR2 => self.toggle_visible(),
            Signal::SIGTERM | Signal::SIGINT => self.quit = true,
            _ => {}
        }
    }

    fn sync_surfaces(&mut self) -> Result<(), String> {
        if !self.display.is_visible() {
            self.surfaces.clear();
            self.dirty = false;
            return Ok(());
        }
        let screen = self.settings.screen_name.clone();
        let mut outputs: Vec<(String, wl_output::WlOutput, OutputInfo)> = Vec::new();
        for output in self.output_state.outputs() {
            if let Some(info) = self.output_state.info(&output) {
                if !screen.is_empty() && info.name.as_deref() != Some(screen.as_str()) {
                    continue;
                }
                if output_logical_size(&info).is_none() {
                    continue;
                }
                let key = info
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("output-{}", output.id().protocol_id()));
                outputs.push((key, output, info));
            }
        }
        let min_logical_width = outputs
            .iter()
            .filter_map(|(_, _, info)| output_logical_size(info))
            .map(|(w, _)| w)
            .min();
        let limit = render::max_text_width(&self.settings, min_logical_width);
        if self
            .display
            .set_max_text_width(limit, &self.settings, &self.fonts)
        {
            self.dirty = true;
        }
        let desired = render::logical_size(&self.display, &self.settings, &self.fonts);
        let eligible: HashSet<String> = outputs.iter().map(|(id, _, _)| id.clone()).collect();
        self.surfaces.retain(|id, _| eligible.contains(id));

        let qh = self.qh.clone();
        for (id, output, info) in &outputs {
            let (logical_w, logical_h) = output_logical_size(info).unwrap();
            let output_scale = info.scale_factor.max(1);
            let entry = self
                .surfaces
                .entry(id.clone())
                .or_insert_with(|| SurfaceSlot {
                    output: output.clone(),
                    layer: None,
                    layout: None,
                    buffer_scale: output_scale,
                    output_scale,
                    configured_size: None,
                    awaiting_configure: false,
                    dirty: false,
                    fractional_scale: None,
                    viewport: None,
                    fractional_scale_120: None,
                });
            entry.output = output.clone();
            entry.output_scale = output_scale;
            if entry.layer.is_none() {
                entry.destroy_protocol_objects();
                let wl_surface = self.compositor.create_surface(&qh);
                let region = self.compositor.wl_compositor().create_region(&qh, ());
                wl_surface.set_input_region(Some(&region));
                region.destroy();
                if let (Some(manager), Some(viewporter)) =
                    (&self.fractional_scale_manager, &self.viewporter)
                {
                    if let (Ok(manager), Ok(viewporter)) = (manager.get(), viewporter.get()) {
                        entry.fractional_scale =
                            Some(manager.get_fractional_scale(&wl_surface, &qh, ()));
                        entry.viewport = Some(viewporter.get_viewport(&wl_surface, &qh, ()));
                    }
                } else if let Some(manager) = &self.fractional_scale_manager {
                    // Fractional scale without viewporter: use it only to pick an integer
                    // buffer scale (ceil(preferred/120)); rendering stays on the integer path.
                    if let Ok(manager) = manager.get() {
                        entry.fractional_scale =
                            Some(manager.get_fractional_scale(&wl_surface, &qh, ()));
                    }
                }
                let layout = compute_layout(
                    &self.settings,
                    logical_w,
                    logical_h,
                    desired,
                    entry.effective_buffer_scale(),
                );
                let layer = self.layer_shell.create_layer_surface(
                    &qh,
                    wl_surface,
                    Layer::Overlay,
                    Some("deltatune"),
                    Some(output),
                );
                layer.set_anchor(layout.anchor);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.set_exclusive_zone(0);
                layer.set_margin(
                    layout.margins.0,
                    layout.margins.1,
                    layout.margins.2,
                    layout.margins.3,
                );
                layer.set_size(layout.size.0, layout.size.1);
                layer.wl_surface().set_buffer_scale(layout.buffer_scale);
                if let Some(viewport) = &entry.viewport {
                    viewport.set_destination(layout.size.0 as i32, layout.size.1 as i32);
                }
                layer.commit();
                entry.layer = Some(layer);
                entry.layout = Some(layout);
                entry.buffer_scale = layout.buffer_scale;
                entry.awaiting_configure = true;
                entry.configured_size = None;
                entry.dirty = true;
            } else {
                let layout = compute_layout(
                    &self.settings,
                    logical_w,
                    logical_h,
                    desired,
                    entry.effective_buffer_scale(),
                );
                if entry.layout != Some(layout) {
                    let needs_configure = match entry.layout {
                        Some(old) => {
                            old.size != layout.size
                                || old.anchor != layout.anchor
                                || old.margins != layout.margins
                        }
                        None => true,
                    };
                    if let Some(layer) = &entry.layer {
                        layer.wl_surface().set_buffer_scale(layout.buffer_scale);
                        if needs_configure {
                            layer.set_size(layout.size.0, layout.size.1);
                            layer.set_anchor(layout.anchor);
                            layer.set_margin(
                                layout.margins.0,
                                layout.margins.1,
                                layout.margins.2,
                                layout.margins.3,
                            );
                            if let Some(viewport) = &entry.viewport {
                                viewport
                                    .set_destination(layout.size.0 as i32, layout.size.1 as i32);
                            }
                            layer.commit();
                        }
                    }
                    entry.layout = Some(layout);
                    entry.buffer_scale = layout.buffer_scale;
                    if needs_configure {
                        entry.awaiting_configure = true;
                    }
                    entry.dirty = true;
                }
            }
        }

        if self.dirty {
            for s in self.surfaces.values_mut() {
                s.dirty = true;
            }
        }
        self.dirty = false;

        let App {
            surfaces,
            display,
            settings,
            fonts,
            pool,
            ..
        } = self;
        for s in surfaces.values_mut() {
            if !(s.dirty
                && !s.awaiting_configure
                && s.layer.is_some()
                && s.configured_size.is_some())
            {
                continue;
            }
            let (cw, ch) = s.configured_size.unwrap();
            if cw == 0 || ch == 0 {
                continue;
            }
            let render_scale = s.effective_render_scale();
            let pw = ((cw as f64 * render_scale).round() as u32).clamp(1, 8192);
            let ph = ((ch as f64 * render_scale).round() as u32).clamp(1, 8192);
            let stride = (pw * 4) as i32;
            let (buffer, canvas) = pool
                .create_buffer(pw as i32, ph as i32, stride, wl_shm::Format::Argb8888)
                .map_err(|e| e.to_string())?;
            render::render(canvas, pw, ph, display, settings, fonts, render_scale);
            let layer = s.layer.as_ref().unwrap();
            let surface = layer.wl_surface();
            if let Some(viewport) = &s.viewport {
                viewport.set_destination(cw as i32, ch as i32);
            }
            if surface.version() >= 4 {
                surface.damage_buffer(0, 0, pw as i32, ph as i32);
            } else {
                surface.damage(0, 0, cw as i32, ch as i32);
            }
            buffer.attach_to(surface).map_err(|e| e.to_string())?;
            layer.commit();
            s.dirty = false;
        }
        Ok(())
    }

    fn rearm_timer(&self) {
        let now = Instant::now();
        let display_target = self.display.next_deadline(&self.settings).map(|secs| {
            self.last_advance
                .checked_add(Duration::from_secs_f64(secs.max(0.0)))
                .unwrap_or(now)
        });
        let progress_target = if self.progress_wanted() {
            Some(self.next_progress_at.unwrap_or(now))
        } else {
            None
        };
        let target = match (display_target, progress_target) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        match target {
            None => set_timerfd(self.timer_fd, None),
            Some(t) => set_timerfd(
                self.timer_fd,
                Some(t.saturating_duration_since(now).as_secs_f64()),
            ),
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_factor: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.dirty = true;
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.dirty = true;
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        self.dirty = true;
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        for s in self.surfaces.values_mut() {
            if s.layer.as_ref() == Some(layer) {
                s.destroy_protocol_objects();
                s.layer = None;
                s.layout = None;
                s.configured_size = None;
                s.awaiting_configure = false;
                s.dirty = false;
                break;
            }
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        for s in self.surfaces.values_mut() {
            if s.layer.as_ref() == Some(layer) {
                let (w, h) = configure.new_size;
                let desired = s.layout.map(|l| l.size).unwrap_or((1, 1));
                let size = if w > 0 && h > 0 { (w, h) } else { desired };
                s.configured_size = Some(size);
                if let Some(viewport) = &s.viewport {
                    viewport.set_destination(size.0 as i32, size.1 as i32);
                }
                s.awaiting_configure = false;
                s.dirty = true;
                break;
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl Dispatch<wl_region::WlRegion, ()> for App {
    fn event(
        _state: &mut Self,
        _proxy: &wl_region::WlRegion,
        _event: <wl_region::WlRegion as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for App {
    fn event(
        state: &mut Self,
        proxy: &WpFractionalScaleV1,
        event: <WpFractionalScaleV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            for s in state.surfaces.values_mut() {
                if s.fractional_scale.as_ref() == Some(proxy) {
                    if s.fractional_scale_120 != Some(scale) {
                        s.fractional_scale_120 = Some(scale);
                        s.dirty = true;
                    }
                    break;
                }
            }
            state.dirty = true;
        }
    }
}

impl Dispatch<WpViewport, ()> for App {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewport,
        _event: <WpViewport as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        unreachable!("wp_viewport has no events in version 1")
    }
}

delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_layer!(App);
delegate_simple!(App, WpFractionalScaleManagerV1, 1);
delegate_simple!(App, WpViewporter, 1);
delegate_registry!(App);

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState];
}

fn main() {
    let cli = match Cli::parse() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("deltatune: {e}");
            std::process::exit(2);
        }
    };
    match cli.action() {
        Action::Help => {
            cli::print_help();
            return;
        }
        Action::Version => {
            println!("deltatune {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Action::ListThemes => {
            cli::print_themes();
            return;
        }
        Action::ListPlayers => match mpris::list_players() {
            Ok(players) => {
                for p in players {
                    println!("{p}");
                }
                return;
            }
            Err(e) => {
                eprintln!("deltatune: {e}");
                std::process::exit(1);
            }
        },
        Action::Show => match load_config_for_action(&cli) {
            Ok((settings, path)) => {
                print_show(&settings, &path);
                return;
            }
            Err(e) => {
                eprintln!("deltatune: {e}");
                std::process::exit(1);
            }
        },
        Action::Preview => {
            if let Err(e) = run_preview(&cli) {
                eprintln!("deltatune: {e}");
                std::process::exit(1);
            }
            return;
        }
        Action::Doctor => {
            std::process::exit(run_doctor(&cli));
        }
        Action::Toggle | Action::Reload => {
            std::process::exit(run_control(&cli));
        }
        Action::Run => {}
    }

    let config_path = cli.config.clone().unwrap_or_else(default_config_path);

    if cli.set_only {
        let mut settings = match load_settings_file(&config_path) {
            Ok((s, _)) => s,
            Err(e) => {
                eprintln!("deltatune: failed to load {}: {e}", config_path.display());
                std::process::exit(1);
            }
        };
        cli.apply_overrides(&mut settings);
        match settings.save_atomic(&config_path) {
            Ok(_) => {
                println!("wrote {}", config_path.display());
                return;
            }
            Err(e) => {
                eprintln!("deltatune: failed to save {}: {e}", config_path.display());
                std::process::exit(1);
            }
        }
    }

    let (mut settings, mut config_raw) = match load_settings_file(&config_path) {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("deltatune: failed to load {}: {e}", config_path.display());
            (Settings::default(), String::new())
        }
    };
    cli.apply_overrides(&mut settings);
    if cli.save {
        match settings.save_atomic(&config_path) {
            Ok(text) => config_raw = text,
            Err(e) => eprintln!("deltatune: failed to save {}: {e}", config_path.display()),
        }
    }
    let config_name = config_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();

    let fonts = match Fonts::load() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("deltatune: {e}");
            std::process::exit(1);
        }
    };

    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("deltatune: cannot connect to Wayland: {e}");
            std::process::exit(1);
        }
    };
    let (globals, mut event_queue) = match registry_queue_init::<App>(&conn) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("deltatune: Wayland registry error: {e}");
            std::process::exit(1);
        }
    };
    let qh = event_queue.handle();
    let compositor = match CompositorState::bind(&globals, &qh) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("deltatune: wl_compositor unavailable: {e}");
            std::process::exit(1);
        }
    };
    let layer_shell = match LayerShell::bind(&globals, &qh) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("deltatune: wlr-layer-shell unavailable: {e}");
            std::process::exit(1);
        }
    };
    let shm = match Shm::bind(&globals, &qh) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("deltatune: wl_shm unavailable: {e}");
            std::process::exit(1);
        }
    };
    let fractional_scale_manager =
        SimpleGlobal::<WpFractionalScaleManagerV1, 1>::bind(&globals, &qh).ok();
    let viewporter = SimpleGlobal::<WpViewporter, 1>::bind(&globals, &qh).ok();
    let output_state = OutputState::new(&globals, &qh);
    let registry_state = RegistryState::new(&globals);
    let pool = match SlotPool::new(512 * 1024, &shm) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deltatune: failed to create shm pool: {e}");
            std::process::exit(1);
        }
    };

    let mut event_loop: EventLoop<App> = match EventLoop::try_new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("deltatune: event loop error: {e}");
            std::process::exit(1);
        }
    };
    let loop_handle = event_loop.handle();

    // Block signals before any worker thread is spawned so the signalfd owns them.
    let signals = match Signals::new(&[
        Signal::SIGUSR1,
        Signal::SIGUSR2,
        Signal::SIGTERM,
        Signal::SIGINT,
    ]) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("deltatune: signal source error: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = loop_handle.insert_source(signals, |event, _, app: &mut App| {
        app.handle_signal(event.signal());
    }) {
        eprintln!("deltatune: failed to insert signal source: {e}");
        std::process::exit(1);
    }

    let (inotify_owned, inotify_fd) = match make_inotify(&config_path) {
        Some((o, fd)) => (Some(o), Some(fd)),
        None => (None, None),
    };
    if let Some(fd) = inotify_owned {
        let source = Generic::new(fd, Interest::READ, Mode::Level);
        if let Err(e) = loop_handle.insert_source(source, |_, _, app: &mut App| {
            app.drain_inotify();
            Ok(PostAction::Continue)
        }) {
            eprintln!("deltatune: failed to watch settings: {e}");
        }
    }

    let (timer_owned, timer_fd) = match make_timerfd() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("deltatune: failed to create timer: {e}");
            std::process::exit(1);
        }
    };
    let timer_source = Generic::new(timer_owned, Interest::READ, Mode::Level);
    if let Err(e) = loop_handle.insert_source(timer_source, |_, _, app: &mut App| {
        let mut expirations: u64 = 0;
        loop {
            let n = unsafe {
                libc::read(
                    app.timer_fd,
                    &mut expirations as *mut u64 as *mut libc::c_void,
                    std::mem::size_of::<u64>(),
                )
            };
            if n != std::mem::size_of::<u64>() as isize {
                break;
            }
        }
        let now = Instant::now();
        app.advance_to(now);
        app.maybe_request_progress(now);
        Ok(PostAction::Continue)
    }) {
        eprintln!("deltatune: failed to insert timer source: {e}");
        std::process::exit(1);
    }

    let (media_tx, media_rx) = channel::<mpris::MediaEvent>();
    if let Err(e) = loop_handle.insert_source(media_rx, |event, _, app: &mut App| {
        if let ChannelEvent::Msg(media_event) = event {
            match media_event {
                mpris::MediaEvent::Media(media) => app.on_mpris(media),
                mpris::MediaEvent::Progress(info) => app.on_progress(info),
            }
        }
    }) {
        eprintln!("deltatune: failed to insert media source: {e}");
        std::process::exit(1);
    }

    let prefs = mpris::new_prefs_handle();
    {
        let mut p = prefs.lock().unwrap();
        p.preferred = settings.preferred_players.clone();
        p.ignore = settings.ignore_players.clone();
    }
    let (prefs_tx, mpris_cmd_tx) = mpris::spawn(prefs.clone(), media_tx.clone());
    drop(media_tx);

    let mut app = App {
        registry_state,
        compositor,
        layer_shell,
        shm,
        output_state,
        fractional_scale_manager,
        viewporter,
        pool,
        qh: qh.clone(),
        surfaces: HashMap::new(),
        settings,
        cli,
        fonts,
        display: Display::new(),
        prefs,
        prefs_tx,
        mpris_cmd_tx,
        next_progress_at: None,
        config_path,
        config_name,
        config_raw,
        last_bad_raw: None,
        inotify_fd,
        timer_fd,
        last_advance: Instant::now(),
        dirty: true,
        quit: false,
    };

    if let Err(e) = event_queue.roundtrip(&mut app) {
        eprintln!("deltatune: Wayland roundtrip failed: {e}");
        std::process::exit(1);
    }

    if let Err(e) = WaylandSource::new(conn.clone(), event_queue).insert(loop_handle.clone()) {
        eprintln!("deltatune: failed to insert Wayland source: {e}");
        std::process::exit(1);
    }

    let pid_path = control::pidfile_path();
    let pidfile = match control::PidFile::create(pid_path.clone()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "deltatune: failed to write PID file {}: {e}",
                pid_path.display()
            );
            std::process::exit(1);
        }
    };

    let mut exit_code = 0;
    loop {
        if let Err(e) = app.sync_surfaces() {
            eprintln!("deltatune: rendering error: {e}");
        }
        if app.quit {
            break;
        }
        app.rearm_timer();
        if let Err(e) = event_loop.dispatch(None, &mut app) {
            eprintln!("deltatune: event loop error: {e}");
            exit_code = 1;
            break;
        }
        if conn.protocol_error().is_some() || conn.backend().last_error().is_some() {
            eprintln!("deltatune: Wayland connection lost");
            exit_code = 1;
            break;
        }
    }
    pidfile.cleanup();
    drop(pidfile);
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}
