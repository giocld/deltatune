# DeltaTune (Rust)

Event-driven now-playing overlay for Wayland compositors implementing
`wlr-layer-shell` (Hyprland). One process handles every monitor, renders
through `wl_shm` without OpenGL, and stops drawing and destroys its layer
surfaces while nothing is playing or after the auto-hide timer expires.

A Rust rewrite of [Toastworth/DeltaTune](https://github.com/Toastworth/deltatune)
with native Wayland/Mpris support, themes, and live `--set` updates. The Nix
package and Hyprland service integration live in
[giocld/nix-config](https://github.com/giocld/nix-config).

## Build

```sh
cargo build --release
./target/release/deltatune --config ./Settings.json
```

Fonts are embedded; only a Wayland session with `wlr-layer-shell` and a
session D-Bus is required at runtime. Run `cargo test` for the config, color,
CLI override, and formatting tests.

Fractional output scaling is supported through `wp_fractional_scale_v1` and
`wp_viewporter` (falling back to integer buffer scale), and CI runs fmt,
clippy, tests, and a release build via GitHub Actions.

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

`Theme: "stylix"` reads `~/.config/stylix/palette.json` (`base05` text,
`base00` outline/panel) and watches the file for live palette changes.

## Settings highlights

- `Theme`: `""`/`custom`, `stylix`, or a preset name (`solitude`, `deltarune`,
  `gameboy`, `amber`, `gruvbox`, `nord`, `dracula`, `tokyo-night`,
  `catppuccin`). Theme presets only choose colors; layout and behavior stay
  untouched.
- `Accent`: master color override.
- `TextColor`, `Outline.Color`, `Background.Color`: explicit colors,
  `"accent"`, or `"auto"`.
- `Format`: template supporting `{title}`, `{artist}`, `{album}`, `{player}`,
  `{status}`, `{statusIcon}`, `{elapsed}`, `{duration}`, and `{progress}`.
- `Progress`: optional playback bar (`Enabled`, `Height`, `Gap`, `Color`,
  `Background`). Disabled by default; when enabled it polls MPRIS `Position`
  and `Rate` at 1 Hz only while the overlay is visible and playing.
- `MaxWidth`: maximum overlay width as a fraction of the output width
  (default `0.92`, `0` disables). Longer text is truncated with `...`.
- `Marquee`: optional scrolling for titles longer than `MaxWidth` (`Enabled`,
  `Speed`, `Gap`, `Pause`), off by default.
- Full layout, animation, preferred/ignored player, auto-hide and opacity
  settings as in DeltaTune 1.2.2.

## CLI tools

```sh
deltatune --show        # print resolved settings and effective colors
deltatune --preview     # print current overlay text (sample metadata if idle)
deltatune --doctor      # check config, fonts, Wayland/layer-shell, D-Bus
deltatune --toggle      # SIGUSR2 to the running instance
deltatune --reload      # SIGUSR1 to the running instance
deltatune --progress --set
deltatune --max-width 0.7 --marquee --set
deltatune --theme stylix --set
```

`--toggle`/`--reload` use `$XDG_RUNTIME_DIR/deltatune.pid` (fallback
`/tmp/deltatune-$UID.pid`) written by the running process.

## Runtime behavior

- MPRIS discovery and updates use D-Bus signals (`NameOwnerChanged` and
  `PropertiesChanged`); there is no polling.
- Animation frames run only during appear/disappear transitions. A static
  visible overlay and the hidden state use no periodic timer.
- When hidden, the layer surface, SHM buffers and timer are released.
- `SIGUSR1` forces a settings reload, `SIGUSR2` hides/shows the overlay,
  `SIGTERM`/`SIGINT` exit cleanly.
- `--list-players` lists active `org.mpris.MediaPlayer2.*` services.
- `--all-screens` is accepted for compatibility; all outputs are used by
  default. Set `ScreenName`/`--screen` to restrict to one output.

Run `deltatune --help` for the complete option list.
