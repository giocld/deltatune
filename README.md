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
`orange`, `skyblue`, `transparent`, or the keyword `accent`. `--set` writes the
settings file atomically and exits; `--save` writes and keeps running.

## Settings highlights

- `Theme`: `""`/`custom` or a preset name (`solitude`, `deltarune`, `gameboy`,
  `amber`, `gruvbox`, `nord`, `dracula`, `tokyo-night`, `catppuccin`).
  Theme presets only choose colors; layout and behavior stay untouched.
- `Accent`: optional master color that overrides the theme/text color.
- `TextColor`, `Outline.Color`, `Background.Color`: explicit colors or
  `"accent"` to follow `Accent`.
- `Format`: template supporting `{title}`, `{artist}`, `{album}`, `{player}`,
  `{status}`, and `{statusIcon}`.
- Full layout, animation, preferred/ignored player, auto-hide and opacity
  settings as in DeltaTune 1.2.2.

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
