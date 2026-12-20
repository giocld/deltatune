mod cli;
mod config;
mod control;
mod display;
mod font;
mod logfile;
mod render;
mod startup;
mod theme;

#[cfg(target_os = "linux")]
mod mpris;
#[cfg(target_os = "linux")]
mod wayland;

#[cfg(windows)]
mod smtc;
#[cfg(windows)]
mod win;

use cli::{Action, Cli};
use config::{default_config_path, Settings};
use display::{MediaInfo, PlaybackStatus};
use font::Fonts;
use std::path::{Path, PathBuf};

/// Set in the child spawned by `--detach`; tells it that the parent may still
/// hold the single-instance lock for a moment while it starts.
const DETACHED_PARENT_ENV: &str = "DELTATUNE_DETACHED_PARENT";

/// Acquire the single-instance lock. A child spawned by `--detach` retries for
/// up to ~3 s because the parent releases the lock only right after spawning.
fn acquire_instance(detached_child: bool) -> Result<control::InstanceGuard, String> {
    if !detached_child {
        return control::acquire_instance();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match control::acquire_instance() {
            Ok(guard) => return Ok(guard),
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
}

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
    println!("TrayIcon: {} (Windows only)", settings.tray_icon);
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

#[cfg(target_os = "linux")]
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

#[cfg(windows)]
fn run_preview(cli: &Cli) -> Result<(), String> {
    let (settings, _) = load_config_for_action(cli)?;
    let prefs = smtc::PlayerPrefs {
        preferred: settings.preferred_players.clone(),
        ignore: settings.ignore_players.clone(),
    };
    let media = match smtc::current_media(&prefs) {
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

#[cfg(not(any(target_os = "linux", windows)))]
fn run_preview(_cli: &Cli) -> Result<(), String> {
    Err("this platform is not supported".into())
}

fn run_list_players() -> Result<Vec<String>, String> {
    #[cfg(target_os = "linux")]
    {
        mpris::list_players()
    }
    #[cfg(windows)]
    {
        smtc::list_players()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Err("this platform is not supported".into())
    }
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

    #[cfg(target_os = "linux")]
    {
        if wayland::doctor_platform(&settings) {
            failed = true;
        }
    }
    #[cfg(windows)]
    {
        if win::doctor_platform(&settings) {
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
    let (kind, action) = match cli.action() {
        Action::Toggle => (control::RunningSignal::Toggle, "toggled overlay in"),
        Action::Reload => (control::RunningSignal::Reload, "reloaded settings in"),
        _ => (control::RunningSignal::Quit, "sent quit to"),
    };
    match control::signal_running(&path, kind) {
        Ok(pid) => {
            println!("deltatune: {action} running instance (pid {pid})");
            if matches!(kind, control::RunningSignal::Quit) {
                if !control::wait_for_exit(std::time::Duration::from_secs(5)) {
                    eprintln!(
                        "deltatune: timed out waiting for running instance (pid {pid}) to exit"
                    );
                    return 1;
                }
                println!("deltatune: running instance exited");
            }
            0
        }
        Err(e) => {
            eprintln!("deltatune: {e}");
            1
        }
    }
}

fn main() {
    let detached_child = std::env::var_os(DETACHED_PARENT_ENV).is_some();
    if detached_child {
        std::env::remove_var(DETACHED_PARENT_ENV);
    }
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
        Action::ListPlayers => match run_list_players() {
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
        Action::Toggle | Action::Reload | Action::Quit => {
            std::process::exit(run_control(&cli));
        }
        Action::InstallStartup => match startup::install() {
            Ok(message) => {
                println!("deltatune: {message}");
                return;
            }
            Err(e) => {
                eprintln!("deltatune: {e}");
                std::process::exit(1);
            }
        },
        Action::UninstallStartup => match startup::uninstall() {
            Ok(message) => {
                println!("deltatune: {message}");
                return;
            }
            Err(e) => {
                eprintln!("deltatune: {e}");
                std::process::exit(1);
            }
        },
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

    // One overlay service per user session. With --detach, check before
    // spawning so the error reaches the terminal instead of the log file.
    let instance = match acquire_instance(detached_child) {
        Ok(guard) => guard,
        Err(e) => {
            eprintln!("deltatune: {e}");
            std::process::exit(1);
        }
    };
    if cli.detach {
        std::process::exit(spawn_detached(&cli, instance));
    }
    // Write the PID file immediately so control commands arriving before the
    // backend is ready cannot race with a stale PID file. The backend's
    // PidFile::create later rewrites the same PID and owns normal cleanup.
    let pid_path = control::pidfile_path();
    let own_pid = std::process::id();
    if let Err(e) = control::write_pidfile(&pid_path, own_pid) {
        eprintln!(
            "deltatune: failed to write PID file {}: {e}",
            pid_path.display()
        );
        std::process::exit(1);
    }
    #[cfg(windows)]
    win::hide_own_console();

    let fonts = match Fonts::load() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("deltatune: {e}");
            let _ = control::remove_pidfile_if(&pid_path, own_pid);
            std::process::exit(1);
        }
    };

    #[cfg(target_os = "linux")]
    let exit_code = wayland::run(cli, config_path, settings, config_raw, config_name, fonts);
    #[cfg(windows)]
    let exit_code = win::run(cli, config_path, settings, config_raw, config_name, fonts);
    #[cfg(not(any(target_os = "linux", windows)))]
    let exit_code = {
        let _ = (cli, config_path, settings, config_raw, config_name, fonts);
        eprintln!("deltatune: this platform is not supported");
        1
    };
    let _ = control::remove_pidfile_if(&pid_path, own_pid);
    drop(instance);
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

/// Re-launch this executable without `--detach`, detached from the terminal,
/// with output appended to the log file next to the PID file. `instance` is
/// held until the child has been spawned and then dropped so the child can
/// take the single-instance lock.
fn spawn_detached(cli: &Cli, instance: control::InstanceGuard) -> i32 {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deltatune: cannot locate own executable: {e}");
            return 1;
        }
    };
    let pid_path = control::pidfile_path();
    let log_path = logfile::log_path_next_to_pidfile(&pid_path);
    let (out, err) = match logfile::open_log_append(&log_path).and_then(|f| Ok((f.try_clone()?, f)))
    {
        Ok((a, b)) => (Stdio::from(a), Stdio::from(b)),
        Err(_) => (Stdio::null(), Stdio::null()),
    };

    let mut cmd = Command::new(exe);
    let args = std::env::args_os()
        .skip(1)
        .enumerate()
        .filter(|(index, _)| !cli.detach_arg_indices.contains(index))
        .map(|(_, arg)| arg);
    cmd.args(args)
        .env(DETACHED_PARENT_ENV, std::process::id().to_string())
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        // CreateProcess inherits every inheritable handle, including this
        // process's own stdout/stderr pipe. The long-lived child would then
        // keep a caller's pipe open, so `$(deltatune --detach)` would hang
        // until the overlay exits. Our std handles are not needed by the child.
        use windows::Win32::Foundation::{SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT};
        use windows::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };
        for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            if let Ok(handle) = unsafe { GetStdHandle(which) } {
                if !handle.is_invalid() {
                    let _ = unsafe {
                        SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
                    };
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // New session: no controlling terminal, so closing it sends no SIGHUP.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("deltatune: failed to start background process: {e}");
            return 1;
        }
    };
    drop(instance);
    let child_pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if control::read_pidfile(&pid_path) == Some(child_pid) && control::instance_running() {
            println!(
                "deltatune: running in background (pid {child_pid}), log: {}",
                log_path.display()
            );
            return 0;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                eprintln!(
                    "deltatune: background process exited during startup ({status}), log: {}",
                    log_path.display()
                );
                print_log_tail(&log_path);
                return 1;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("deltatune: failed to check background process: {e}");
                return 1;
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!(
                "deltatune: timed out waiting for background process (pid {child_pid}) to start, log: {}",
                log_path.display()
            );
            print_log_tail(&log_path);
            return 1;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn print_log_tail(log_path: &Path) {
    let tail = logfile::tail_lines(log_path, 10);
    if !tail.is_empty() {
        eprintln!("--- last lines of {} ---", log_path.display());
        eprintln!("{tail}");
    }
}
