use crate::config::Settings;
use crate::font::Fonts;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub player: String,
    pub status: PlaybackStatus,
}

pub fn media_filter_passes(media: &MediaInfo) -> bool {
    if media.artist.is_empty() && media.title.is_empty() {
        return false;
    }
    if media.title.ends_with("/ X") || media.title.ends_with("/ Twitter") {
        return false;
    }
    true
}

fn clean_media(media: &MediaInfo) -> MediaInfo {
    let mut title = media.title.clone();
    let mut artist = media.artist.clone();
    let has_title = !title.is_empty();
    let has_artist = !artist.is_empty();

    if has_title {
        title = title.trim().to_string();
    }
    if has_artist {
        artist = artist.trim().to_string();
        if artist.ends_with(" - Topic") {
            artist.truncate(artist.len().saturating_sub(8));
        }
    }
    if !artist.is_empty() && !title.is_empty() {
        let prefix = format!("{artist} - ");
        if let Some(rest) = title.strip_prefix(&prefix) {
            title = rest.to_string();
        }
        let suffix = format!(" - {artist}");
        if title.ends_with(&suffix) {
            if let Some(idx) = title.rfind(&suffix) {
                title.truncate(idx);
            }
        }
    }
    if let Some(rest) = title.strip_prefix("\u{25B6}\u{FE0E} ") {
        title = rest.to_string();
    }
    MediaInfo {
        title,
        artist,
        album: media.album.clone(),
        player: media.player.clone(),
        status: media.status,
    }
}

pub fn format_media(media: &MediaInfo, settings: &Settings) -> String {
    let media = clean_media(media);
    if !settings.format.trim().is_empty() {
        let status = match media.status {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
        };
        let icon = if media.status == PlaybackStatus::Paused { "⏸" } else { "♪" };
        return settings
            .format
            .replace("{title}", &media.title)
            .replace("{artist}", &media.artist)
            .replace("{album}", &media.album)
            .replace("{player}", &media.player)
            .replace("{status}", status)
            .replace("{statusIcon}", icon);
    }

    let mut out = String::new();
    let has_title = !media.title.is_empty();
    let has_artist = !media.artist.is_empty();
    if media.status == PlaybackStatus::Paused && settings.show_playback_status {
        out.push_str("⏸~\u{2009}\u{2009}\u{2009}");
    } else {
        out.push_str("♪~\u{2009}\u{2009}\u{2009}");
    }
    if has_artist && settings.show_artist_name {
        out.push_str(&media.artist);
        if has_title {
            out.push_str(" - ");
        }
    }
    if has_title {
        out.push_str(&media.title);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    Hidden,
    AppearingDelay,
    Appearing,
    Visible,
    Disappearing,
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub state: SlotState,
    pub content: Option<MediaInfo>,
    pub text: String,
    pub text_width: f32,
    pub timer: f64,
    pub opacity: f32,
    pub offset_x: f32,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            state: SlotState::Hidden,
            content: None,
            text: String::new(),
            text_width: 0.0,
            timer: 0.0,
            opacity: 0.0,
            offset_x: 0.0,
        }
    }
}

impl Slot {
    fn set_state(&mut self, state: SlotState) {
        self.state = state;
        self.timer = 0.0;
        match state {
            SlotState::Hidden => {
                self.opacity = 0.0;
                self.offset_x = 0.0;
            }
            SlotState::AppearingDelay => {
                self.opacity = 0.0;
                self.offset_x = 0.0;
            }
            SlotState::Appearing => {
                self.opacity = 0.0;
                self.offset_x = 0.0;
            }
            SlotState::Visible => {
                self.opacity = 1.0;
                self.offset_x = 0.0;
            }
            SlotState::Disappearing => {
                self.opacity = 1.0;
                self.offset_x = 0.0;
            }
        }
    }

    fn set_content(&mut self, media: MediaInfo, settings: &Settings, fonts: &Fonts) {
        self.text = format_media(&media, settings);
        self.content = Some(media);
        if !matches!(self.state, SlotState::Disappearing | SlotState::Hidden) {
            self.text_width = fonts.measure(&self.text);
        }
    }

    pub fn is_drawn(&self) -> bool {
        !matches!(self.state, SlotState::Hidden | SlotState::AppearingDelay)
    }

    /// Advance state timers by `dt` seconds. Returns true when a redraw is needed.
    fn tick(&mut self, dt: f64, settings: &Settings) -> bool {
        match self.state {
            SlotState::Hidden => false,
            SlotState::AppearingDelay => {
                let delay = settings.animation.delay_duration as f64;
                let mut remaining = dt;
                let left = (delay - self.timer).max(0.0);
                if remaining >= left {
                    remaining -= left;
                    self.state = SlotState::Appearing;
                    self.timer = 0.0;
                    self.opacity = 0.0;
                    self.offset_x = 0.0;
                    if remaining > 0.0 {
                        self.tick_appearing(remaining, settings);
                    }
                    true
                } else {
                    self.timer += remaining;
                    false
                }
            }
            SlotState::Appearing => {
                self.tick_appearing(dt, settings);
                true
            }
            SlotState::Visible => {
                let mut changed = false;
                self.opacity = 1.0;
                self.offset_x = 0.0;
                self.timer += dt;
                let hide_after = if let Some(h) = settings.hide_automatically {
                    Some(h as f64)
                } else if !settings.show_playback_status {
                    match self.content.as_ref().map(|c| c.status) {
                        Some(PlaybackStatus::Paused) | Some(PlaybackStatus::Stopped) | None => {
                            Some(2.5)
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(h) = hide_after {
                    if self.timer >= h {
                        self.state = SlotState::Disappearing;
                        self.timer = 0.0;
                        self.opacity = 1.0;
                        self.offset_x = 0.0;
                        changed = true;
                    }
                }
                changed
            }
            SlotState::Disappearing => {
                let dur = settings.animation.disappear_duration as f64;
                let left = (dur - self.timer).max(0.0);
                if dt >= left {
                    self.state = SlotState::Hidden;
                    self.timer = 0.0;
                    self.opacity = 0.0;
                    self.offset_x = 0.0;
                    return true;
                }
                self.timer += dt;
                let progress = if dur > 0.0 { (self.timer / dur).min(1.0) as f32 } else { 1.0 };
                self.opacity = ((1.0 - progress) * 1.25 - 0.25).clamp(0.0, 1.0);
                let slide = -settings.animation.slide_distance * settings.scale_factor as f32;
                self.offset_x = quad(slide, 0.0, 1.0 - progress);
                true
            }
        }
    }

    fn tick_appearing(&mut self, dt: f64, settings: &Settings) {
        let dur = settings.animation.appear_duration as f64;
        let left = (dur - self.timer).max(0.0);
        if dt >= left {
            self.state = SlotState::Visible;
            self.timer = 0.0;
            self.opacity = 1.0;
            self.offset_x = 0.0;
            return;
        }
        self.timer += dt;
        let progress = if dur > 0.0 { (self.timer / dur).min(1.0) as f32 } else { 1.0 };
        self.opacity = (progress * 1.25 - 0.25).clamp(0.0, 1.0);
        let slide = settings.animation.slide_distance * settings.scale_factor as f32;
        self.offset_x = quad(slide, 0.0, progress);
    }

    fn next_deadline(&self, settings: &Settings) -> Option<f64> {
        match self.state {
            SlotState::Hidden => None,
            SlotState::AppearingDelay => {
                Some(((settings.animation.delay_duration as f64) - self.timer).max(0.0))
            }
            SlotState::Appearing => {
                let left = ((settings.animation.appear_duration as f64) - self.timer).max(0.0);
                Some(left.min(1.0 / 60.0))
            }
            SlotState::Disappearing => {
                let left = ((settings.animation.disappear_duration as f64) - self.timer).max(0.0);
                Some(left.min(1.0 / 60.0))
            }
            SlotState::Visible => {
                let hide_after = if let Some(h) = settings.hide_automatically {
                    Some(h as f64)
                } else if !settings.show_playback_status {
                    match self.content.as_ref().map(|c| c.status) {
                        Some(PlaybackStatus::Paused) | Some(PlaybackStatus::Stopped) | None => {
                            Some(2.5)
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                hide_after.map(|h| (h - self.timer).max(0.0))
            }
        }
    }
}

fn quad(a: f32, b: f32, t: f32) -> f32 {
    let one_minus = 1.0 - t;
    let progress = 1.0 - one_minus * one_minus;
    a + (b - a) * progress
}

pub struct Display {
    pub primary: Slot,
    pub secondary: Slot,
    pub current: Option<MediaInfo>,
    pub visible_override: bool,
}

impl Display {
    pub fn new() -> Self {
        Self {
            primary: Slot::default(),
            secondary: Slot::default(),
            current: None,
            visible_override: true,
        }
    }

    pub fn on_media(
        &mut self,
        update: Option<MediaInfo>,
        settings: &Settings,
        fonts: &Fonts,
    ) -> bool {
        let old = self.current.clone().unwrap_or_default();
        let new = update.clone().unwrap_or_default();
        let title_changed = new.title != old.title;
        let artist_changed = new.artist != old.artist;
        let extra_changed = new.album != old.album || new.player != old.player;
        let text_changed = title_changed || artist_changed || extra_changed;
        let status_changed = new.status != old.status;
        let status = new.status;

        if update.is_some() {
            self.current = update.clone();
        } else {
            self.current = None;
        }

        let mut dirty = false;

        if status == PlaybackStatus::Stopped || update.is_none() {
            if !matches!(self.primary.state, SlotState::Disappearing | SlotState::Hidden) {
                self.primary.set_state(SlotState::Disappearing);
                dirty = true;
            }
            if let Some(media) = update {
                if !matches!(self.primary.state, SlotState::Disappearing | SlotState::Hidden) {
                    self.primary.set_content(media, settings, fonts);
                    dirty = true;
                }
            }
            return dirty;
        }

        let mut should_update = if settings.show_playback_status {
            text_changed || status_changed
        } else {
            text_changed
        };
        if !should_update && !settings.show_playback_status && status_changed
            && status == PlaybackStatus::Playing
        {
            should_update = true;
        }

        let showable = if settings.show_playback_status {
            status != PlaybackStatus::Stopped
        } else {
            status == PlaybackStatus::Playing
        };

        if should_update && self.visible_override && showable {
            match self.primary.state {
                SlotState::Hidden => {
                    self.swap_and_show();
                    dirty = true;
                }
                SlotState::AppearingDelay | SlotState::Appearing => {}
                SlotState::Visible => {
                    if text_changed {
                        self.swap_and_show();
                        dirty = true;
                    } else {
                        self.primary.set_state(SlotState::Visible);
                        dirty = true;
                    }
                }
                SlotState::Disappearing => {
                    self.swap_and_show();
                    dirty = true;
                }
            }
        }

        if !matches!(self.primary.state, SlotState::Disappearing | SlotState::Hidden) {
            if let Some(media) = update {
                self.primary.set_content(media, settings, fonts);
                dirty = true;
            }
        }
        dirty
    }

    fn swap_and_show(&mut self) {
        std::mem::swap(&mut self.primary, &mut self.secondary);
        if self.secondary.state == SlotState::Hidden {
            self.primary.set_state(SlotState::Appearing);
        } else {
            if self.secondary.state != SlotState::Disappearing {
                self.secondary.set_state(SlotState::Disappearing);
            }
            self.primary.set_state(SlotState::AppearingDelay);
        }
    }

    pub fn tick(&mut self, dt: f64, settings: &Settings) -> bool {
        let a = self.primary.tick(dt, settings);
        let b = self.secondary.tick(dt, settings);
        a || b
    }

    pub fn next_deadline(&self, settings: &Settings) -> Option<f64> {
        let a = self.primary.next_deadline(settings);
        let b = self.secondary.next_deadline(settings);
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (Some(x), None) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.primary.state != SlotState::Hidden || self.secondary.state != SlotState::Hidden
    }

    pub fn window_text_width(&self) -> f32 {
        if self.primary.state != SlotState::Hidden {
            self.primary.text_width
        } else if self.secondary.state != SlotState::Hidden {
            self.secondary.text_width
        } else {
            0.0
        }
    }

    pub fn refresh_for_settings(&mut self, settings: &Settings, fonts: &Fonts) -> bool {
        let mut dirty = false;
        if !matches!(self.primary.state, SlotState::Disappearing | SlotState::Hidden) {
            if let Some(content) = self.current.clone() {
                self.primary.set_content(content, settings, fonts);
                dirty = true;
            }
        }
        if !matches!(self.secondary.state, SlotState::Disappearing | SlotState::Hidden) {
            if let Some(content) = self.secondary.content.clone() {
                self.secondary.set_content(content, settings, fonts);
                dirty = true;
            }
        }
        dirty
    }

    pub fn toggle_visible(&mut self, settings: &Settings, fonts: &Fonts) -> bool {
        self.visible_override = !self.visible_override;
        if !self.visible_override {
            if self.primary.state != SlotState::Hidden {
                self.primary.set_state(SlotState::Disappearing);
            }
            self.secondary.set_state(SlotState::Hidden);
            return true;
        }
        if self.primary.state == SlotState::Hidden && self.secondary.state == SlotState::Hidden {
            if let Some(content) = self.current.clone() {
                let showable = if settings.show_playback_status {
                    content.status != PlaybackStatus::Stopped
                } else {
                    content.status == PlaybackStatus::Playing
                };
                if showable && media_filter_passes(&content) {
                    self.primary.set_content(content, settings, fonts);
                    self.primary.set_state(SlotState::Appearing);
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media() -> MediaInfo {
        MediaInfo {
            title: "Artist - Song Name - Artist".into(),
            artist: "Artist - Topic".into(),
            album: "Album".into(),
            player: "spotify".into(),
            status: PlaybackStatus::Playing,
        }
    }

    #[test]
    fn cleans_topic_prefix_suffix() {
        let cleaned = clean_media(&media());
        assert_eq!(cleaned.artist, "Artist");
        assert_eq!(cleaned.title, "Song Name");
    }

    #[test]
    fn default_format_show_artist_toggle() {
        let mut s = Settings::default();
        let out = format_media(&media(), &s);
        assert_eq!(out, "♪~\u{2009}\u{2009}\u{2009}Artist - Song Name");
        s.show_artist_name = false;
        assert_eq!(format_media(&media(), &s), "♪~\u{2009}\u{2009}\u{2009}Song Name");
        s.show_playback_status = true;
        let mut paused = media();
        paused.status = PlaybackStatus::Paused;
        assert!(format_media(&paused, &s).starts_with("⏸~"));
    }

    #[test]
    fn custom_template_placeholders() {
        let s = Settings { format: "{player}: {title} [{album}] {artist} {status} {statusIcon}".into(), ..Settings::default() };
        let out = format_media(&media(), &s);
        assert_eq!(out, "spotify: Song Name [Album] Artist Playing ♪");
        let mut paused = media();
        paused.status = PlaybackStatus::Paused;
        let out = format_media(&paused, &s);
        assert!(out.ends_with("Paused ⏸"));
    }

    #[test]
    fn media_filter_rules() {
        let mut m = MediaInfo::default();
        assert!(!media_filter_passes(&m));
        m.title = "video / X".into();
        assert!(!media_filter_passes(&m));
        m.title = "Real song".into();
        assert!(media_filter_passes(&m));
    }
}
