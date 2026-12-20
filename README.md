<p align="center">
  <img src="assets/banner.png" alt="DeltaTune" width="640">
</p>

<p align="center">
  <a href="https://github.com/giocld/deltatune/releases/latest"><img src="https://img.shields.io/github/v/release/giocld/deltatune?style=flat-square" alt="release"></a>
  <a href="https://github.com/giocld/deltatune/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/giocld/deltatune/ci.yml?branch=main&style=flat-square&label=ci" alt="ci"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/giocld/deltatune?style=flat-square" alt="license"></a>
</p>

Shows what's playing in a small pixel-font overlay in the corner of your
screen, then gets out of the way. Works on Wayland compositors with
`wlr-layer-shell` (Hyprland, Sway, ...) and on Windows 10/11.

A Rust rewrite of [Toastworth/DeltaTune](https://github.com/Toastworth/deltatune)
with native MPRIS support on Linux, SMTC support on Windows, themes, and live
`--set` updates. The Nix package and Hyprland service live in
[giocld/nix-config](https://github.com/giocld/nix-config).

<p align="center">
  <img src="assets/overlay.png" alt="The overlay: default style on top, with the background panel enabled below" width="720">
</p>

## Download

| Platform | Download |
|---|---|
| Windows x64 | [deltatune.exe](https://github.com/giocld/deltatune/releases/latest/download/deltatune-windows-x86_64-deltatune.exe) · [deltatunew.exe](https://github.com/giocld/deltatune/releases/latest/download/deltatune-windows-x86_64-deltatunew.exe) · [both (.tar.gz)](https://github.com/giocld/deltatune/releases/latest/download/deltatune-windows-x86_64.tar.gz) |
| Linux x64 | [deltatune](https://github.com/giocld/deltatune/releases/latest/download/deltatune-linux-x86_64-deltatune) · [.tar.gz](https://github.com/giocld/deltatune/releases/latest/download/deltatune-linux-x86_64.tar.gz) |

Older versions are on the [releases page](https://github.com/giocld/deltatune/releases).

On Windows, put both exes in the same folder and run
`deltatune --install-startup` once to start it at login (it launches through
`deltatunew.exe`, so no console window pops up). The tray icon has
everything else. On Linux, `chmod +x` the binary and run
`deltatune --detach`, or add it to your compositor's autostart.

Fonts are embedded; there's nothing else to install.

## Building from source

```sh
cargo build --release
./target/release/deltatune --config ./Settings.json
```

On Windows:

```powershell
cargo build --release
.\target\release\deltatune.exe --config .\Settings.json
```

Fonts are embedded. On Linux a Wayland session with `wlr-layer-shell` and a
session D-Bus are required; on Windows no extra runtime is needed (SMTC is
part of Windows 10 1809+). Run `cargo test` for the config, color, CLI
override, and formatting tests.

Building on Windows needs the MSVC toolchain (Rust `x86_64-pc-windows-msvc`
plus the Visual Studio C++ Build Tools):

```powershell
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

## Running in the background

Only one overlay service runs per user session; starting a second one prints
the running PID and exits with status 1 (a named mutex on Windows, an `flock`
on the PID file directory on Linux).

```sh
deltatune --detach      # start the overlay detached from the terminal
deltatune --quit        # stop it again (waits until the service has exited)
```

`--detach` re-launches deltatune without a terminal and appends its output to
a log file next to the PID file, named after it (`$XDG_RUNTIME_DIR/deltatune.log`,
or `/tmp/deltatune-$UID.log` for the Linux fallback; `%LOCALAPPDATA%\deltatune\deltatune.log`
on Windows). Once the log exceeds 1 MiB it is rotated to `<log>.old` at the
next detach. `--detach` waits until the
background process has written its PID file and holds the single-instance
lock, and prints the last lines of the log if the process exits during
startup. `--quit` waits (up to 5 seconds) for the running service to release
the single-instance lock, so `deltatune --quit && deltatune --detach` works.

```sh
deltatune --install-startup     # start automatically at login
deltatune --uninstall-startup   # remove the login startup entry
```

On Windows the build also produces `deltatunew.exe` next to `deltatune.exe`: a
windowless launcher that starts `deltatune.exe` with the same arguments,
`CREATE_NO_WINDOW`, and stdout/stderr redirected to
`%LOCALAPPDATA%\deltatune\deltatune.log` (with the same 1 MiB rotation), so
no console window flashes at login. `--install-startup` writes
`"<dir>\deltatunew.exe"` under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (value `DeltaTune`); on
Linux it writes `$XDG_CONFIG_HOME/autostart/deltatune.desktop` (fallback
`~/.config/autostart/deltatune.desktop`) with `Exec=<path> --detach`.
`--uninstall-startup` removes that entry. `taskkill /IM deltatune.exe`
(without `/F`) also exits cleanly.

On Windows the running overlay shows a notification-area (system tray) icon
when `TrayIcon` is enabled (the default):

- Left-click toggles the overlay visibility.
- Right-click opens a menu with **Show/Hide overlay**, **Reload settings**,
  **Open settings file**, **Open log file**, **Start at login** (a checkbox
  with the same effect as `--install-startup`), and **Quit**.
- Hovering the icon shows the current track in its tooltip.
- Disable it with `--no-tray --set` or `"TrayIcon": false`; the setting
  hot-reloads while running. It has no effect on Linux.

## Platform backends

- **Linux/Wayland**: `wlr-layer-shell` overlay surfaces with `wl_shm`,
  MPRIS over D-Bus, inotify config watching, `timerfd`, and Unix signals.
- **Windows**: one borderless, click-through, per-pixel-alpha, always-on-top
  layered window per monitor (`UpdateLayeredWindow`, per-monitor DPI aware),
  media metadata/status/timeline from the Windows SMTC API, and the overlay
  reads the same settings template. The Windows build uses the `windows` crate
  and is compiled only on Windows; the Linux dependencies are compiled only
  on Linux.

Fractional output scaling is supported through `wp_fractional_scale_v1` and
`wp_viewporter` (falling back to integer buffer scale) on Wayland, and through
per-monitor DPI scaling on Windows. CI runs fmt, clippy, tests, and a release
build on both Linux and Windows via GitHub Actions.

## Quick color and accent changes

The running service hot-reloads `Settings.json` within milliseconds.

```sh
# Single accent + live reload, no editor needed
deltatune --accent orange --set
deltatune --accent "#ff7a00" --set

# Apply a built-in theme (see all presets with --list-themes)
deltatune --list-themes
deltatune --theme dracula --set
deltatune --theme gruvbox --background "#282828CC" --radius 6 --padding 8 --set

# Back to explicit custom colors (folds current theme/accent into fields)
deltatune --theme custom --color "#CACCCCFF" --outline "#0E1012FF" --set

# Clear an accent override
deltatune --no-accent --set
```

Colors accept `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, color names such as
`orange`, `skyblue`, `transparent`, or the keyword `accent`. `Accent` drives
text, outline and panel color; explicit `--color`, `--outline` or `--background`
override only the named part. `Outline.Color` and `Background.Color` also
accept `"auto"` to derive a dark tinted shade from the effective text color.
`--set` writes the settings file atomically and exits; `--save` writes and
keeps running.

Default settings paths:

- Linux: `$XDG_DATA_HOME/deltatune/Settings.json`, or
  `~/.local/share/deltatune/Settings.json`.
- Windows: `%APPDATA%\deltatune\Settings.json`.

`Theme: "stylix"` reads `~/.config/stylix/palette.json` (or
`%USERPROFILE%\.config\stylix\palette.json` when `HOME` is unset) with
`base05` text and `base00` outline/panel, and watches the file for live
palette changes.

## Settings highlights

- `Theme`: `""`/`custom`, `stylix`, or a preset name (`solitude`, `deltarune`,
  `gameboy`, `amber`, `gruvbox`, `nord`, `dracula`, `tokyo-night`,
  `catppuccin`). Theme presets only choose colors; layout and behavior stay
  untouched.
- `Accent`: master color override.
- `TrayIcon`: Windows only; show the notification-area tray icon (default
  `true`, `--tray` / `--no-tray`).
- `TextColor`, `Outline.Color`, `Background.Color`: explicit colors,
  `"accent"`, or `"auto"`.
- `Format`: template supporting `{title}`, `{artist}`, `{album}`, `{player}`,
  `{status}`, `{statusIcon}`, `{elapsed}`, `{duration}`, and `{progress}`.
- `Progress`: optional playback bar (`Enabled`, `Height`, `Gap`, `Color`,
  `Background`). Disabled by default; when enabled it polls playback position
  and rate at 1 Hz only while playing (MPRIS on Linux, SMTC timeline on
  Windows).
- `MaxWidth`: maximum overlay width as a fraction of the output width
  (default `0.92`, `0` disables). Longer text is truncated with `...`.
- `Marquee`: optional scrolling for titles longer than `MaxWidth` (`Enabled`,
  `Speed`, `Gap`, `Pause`), off by default.
- Full layout, animation, preferred/ignored player, auto-hide and opacity
  settings as in DeltaTune 1.2.2. `PreferredPlayers`/`IgnorePlayers` match
  case-insensitively against player names (`spotify`, `firefox`, ...); on
  Windows they also match the raw app user model id
  (`Spotify.exe_spotify.exe!Spotify`).
- `ScreenName`/`--screen`: restrict to one monitor. Linux uses the output name
  (e.g. `eDP-1`); Windows asks for the device name or its short form
  (`\\.\DISPLAY1` or `DISPLAY1`). Empty means all monitors.

## CLI tools

```sh
deltatune --show        # print resolved settings and effective colors
deltatune --preview     # print current overlay text (sample metadata if idle)
deltatune --doctor      # check config, fonts, display backend, media sessions
deltatune --toggle      # hide/show the running overlay
deltatune --reload      # reload settings in the running overlay
deltatune --quit        # stop the running overlay and wait for it to exit
deltatune --install-startup   # start automatically at login
deltatune --uninstall-startup # remove the login startup entry
deltatune --progress --set
deltatune --max-width 0.7 --marquee --set
deltatune --theme stylix --set
```

`--toggle`/`--reload`/`--quit` look up the running process via its PID file
and check that the process exists and holds the single-instance lock, then use
`SIGUSR2`/`SIGUSR1`/`SIGTERM` on Linux, or post messages to the overlay's
hidden host window on Windows. The PID file is
`$XDG_RUNTIME_DIR/deltatune.pid` (fallback `/tmp/deltatune-$UID.pid`) on Linux
and `%LOCALAPPDATA%\deltatune\deltatune.pid` (fallback `%TEMP%\deltatune.pid`)
on Windows.

## Runtime behavior

- MPRIS discovery and updates use D-Bus signals (`NameOwnerChanged` and
  `PropertiesChanged`); there is no polling on Linux. On Windows, SMTC session,
  media, playback and timeline events arrive as WinRT callbacks, backed by a
  1 s (playing) / 2 s (idle) refresh because some apps report changes late;
  the settings file is checked every 250 ms instead of using inotify.
- Animation frames run only during appear/disappear transitions (plus marquee
  scrolling). A static visible overlay and the hidden state use no periodic
  animation timer.
- When hidden, the layer surfaces/SHM buffers on Wayland and the layered
  windows/DIBs on Windows are released.
- Linux signals: `SIGUSR1` forces a settings reload, `SIGUSR2` hides/shows the
  overlay, `SIGTERM`/`SIGINT` exit cleanly. Windows exits cleanly on Ctrl+C or
  Ctrl+Break and handles display/DPI changes.
- `--list-players` lists active `org.mpris.MediaPlayer2.*` services on Linux
  and active SMTC app sessions on Windows.
- `--all-screens` is accepted for compatibility; all outputs/monitors are used
  by default. Set `ScreenName`/`--screen` to restrict to one.

Run `deltatune --help` for the complete option list.
