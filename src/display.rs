use crate::config::Settings;
use crate::font::Fonts;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub player: String,
    pub status: PlaybackStatus,
    pub duration_us: Option<i64>,
    pub position_us: i64,
    pub playback_rate: f64,
}

impl Default for MediaInfo {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            player: String::new(),
            status: PlaybackStatus::default(),
            duration_us: None,
            position_us: 0,
            playback_rate: 1.0,
        }
    }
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
        duration_us: media.duration_us,
        position_us: media.position_us,
        playback_rate: media.playback_rate,
    }
}

fn format_time_us(us: i64) -> String {
    let total_secs = (us.max(0) / 1_000_000) as u64;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn progress_percent(position_us: i64, duration_us: Option<i64>) -> i64 {
    match duration_us {
        Some(d) if d > 0 => {
            let pos = position_us.max(0).min(d) as f64;
            ((pos / d as f64) * 100.0).round().clamp(0.0, 100.0) as i64
        }
        _ => 0,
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
        let icon = if media.status == PlaybackStatus::Paused {
            "⏸"
        } else {
            "♪"
        };
        let duration = media.duration_us.filter(|d| *d > 0);
        let elapsed = format_time_us(media.position_us);
        let duration_text = duration
            .map(format_time_us)
            .unwrap_or_else(|| "0:00".to_string());
        let progress = format!("{}%", progress_percent(media.position_us, duration));
        return settings
            .format
            .replace("{title}", &media.title)
            .replace("{artist}", &media.artist)
            .replace("{album}", &media.album)
            .replace("{player}", &media.player)
            .replace("{status}", status)
            .replace("{statusIcon}", icon)
            .replace("{elapsed}", &elapsed)
            .replace("{duration}", &duration_text)
            .replace("{progress}", &progress);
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
    pub full_text: String,
    pub full_text_width: f32,
    pub marquee_overflow: bool,
    pub marquee_timer: f64,
    pub marquee_offset: f32,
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
            full_text: String::new(),
            full_text_width: 0.0,
            marquee_overflow: false,
            marquee_timer: 0.0,
            marquee_offset: 0.0,
            timer: 0.0,
            opacity: 0.0,
            offset_x: 0.0,
        }
    }
}

pub fn truncate_text(text: &str, fonts: &Fonts, max_width: f32) -> String {
    if fonts.measure(text) <= max_width {
        return text.to_string();
    }
    let ellipsis = "...";
    let ellipsis_width = fonts.measure(ellipsis);
    if max_width <= ellipsis_width {
        let mut out = String::new();
        let mut width = 0.0;
        for ch in ellipsis.chars() {
            let cw = fonts.advance(ch);
            if width + cw > max_width {
                break;
            }
            width += cw;
            out.push(ch);
        }
        return out;
    }
    let budget = max_width - ellipsis_width;
    let mut out = String::new();
    let mut width = 0.0;
    for ch in text.chars() {
        let cw = fonts.advance(ch);
        if width + cw > budget {
            break;
        }
        width += cw;
        out.push(ch);
    }
    out.push_str(ellipsis);
    out
}

/// Scroll offset in font pixels for a marquee with an initial pause and a gap
/// between the end of the text and the next copy.
pub fn marquee_offset(elapsed: f64, pause: f64, speed: f32, text_width: f32, gap: f32) -> f32 {
    let period = (text_width + gap.max(0.0)).max(0.001) as f64;
    let active = (elapsed - pause.max(0.0)).max(0.0);
    let distance = active * speed.max(0.0) as f64;
    (distance % period) as f32
}

impl Slot {
    fn set_state(&mut self, state: SlotState) {
        self.state = state;
        self.timer = 0.0;
        match state {
            SlotState::Hidden => {
                self.opacity = 0.0;
                self.offset_x = 0.0;
                self.marquee_timer = 0.0;
                self.marquee_offset = 0.0;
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

    fn relayout(
        &mut self,
        settings: &Settings,
        fonts: &Fonts,
        max_text_width: Option<f32>,
        force_reset_scroll: bool,
    ) -> bool {
        let old_text = self.text.clone();
        let old_width = self.text_width;
        let old_overflow = self.marquee_overflow;

        self.full_text_width = fonts.measure(&self.full_text);
        let limit = max_text_width.filter(|w| *w > 0.0);
        let overflow = limit.is_some_and(|l| self.full_text_width > l);
        if overflow && settings.marquee.enabled {
            self.text = self.full_text.clone();
            self.text_width = limit.unwrap_or(self.full_text_width);
            self.marquee_overflow = true;
        } else if overflow {
            let l = limit.unwrap_or(self.full_text_width);
            self.text = truncate_text(&self.full_text, fonts, l);
            self.text_width = fonts.measure(&self.text);
            self.marquee_overflow = false;
        } else {
            self.text = self.full_text.clone();
            self.text_width = self.full_text_width;
            self.marquee_overflow = false;
        }

        let reset_scroll = force_reset_scroll
            || (self.marquee_overflow && !old_overflow)
            || (!self.marquee_overflow && old_overflow);
        if reset_scroll || !self.marquee_overflow {
            self.marquee_timer = 0.0;
            self.marquee_offset = 0.0;
        }
        old_text != self.text
            || old_width != self.text_width
            || old_overflow != self.marquee_overflow
            || reset_scroll
    }

    fn set_content(
        &mut self,
        media: MediaInfo,
        settings: &Settings,
        fonts: &Fonts,
        max_text_width: Option<f32>,
    ) {
        self.full_text = format_media(&media, settings);
        self.content = Some(media);
        if !matches!(self.state, SlotState::Disappearing | SlotState::Hidden) {
            self.relayout(settings, fonts, max_text_width, true);
        }
    }

    fn set_progress(
        &mut self,
        position_us: i64,
        duration_us: Option<i64>,
        playback_rate: f64,
        settings: &Settings,
        fonts: &Fonts,
        max_text_width: Option<f32>,
    ) -> bool {
        let Some(content) = self.content.as_mut() else {
            return false;
        };
        let position_us = position_us.max(0);
        let duration_us = duration_us.or(content.duration_us);
        let playback_rate = if playback_rate.is_finite() && playback_rate > 0.0 {
            playback_rate
        } else {
            1.0
        };
        if content.position_us == position_us
            && content.duration_us == duration_us
            && content.playback_rate == playback_rate
        {
            return false;
        }
        content.position_us = position_us;
        content.duration_us = duration_us;
        content.playback_rate = playback_rate;
        self.full_text = format_media(content, settings);
        self.relayout(settings, fonts, max_text_width, false)
    }

    pub fn is_drawn(&self) -> bool {
        !matches!(self.state, SlotState::Hidden | SlotState::AppearingDelay)
    }

    fn tick_marquee(&mut self, dt: f64, settings: &Settings) -> bool {
        if self.state != SlotState::Visible || !self.marquee_overflow || !settings.marquee.enabled {
            return false;
        }
        self.marquee_timer += dt;
        let offset = marquee_offset(
            self.marquee_timer,
            settings.marquee.pause as f64,
            settings.marquee.speed,
            self.full_text_width,
            settings.marquee.gap,
        );
        let changed = (offset - self.marquee_offset).abs() > 1e-6;
        self.marquee_offset = offset;
        changed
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
                let progress = if dur > 0.0 {
                    (self.timer / dur).min(1.0) as f32
                } else {
                    1.0
                };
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
        let progress = if dur > 0.0 {
            (self.timer / dur).min(1.0) as f32
        } else {
            1.0
        };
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

fn same_track(a: &MediaInfo, b: &MediaInfo) -> bool {
    a.title == b.title && a.artist == b.artist && a.album == b.album && a.player == b.player
}

pub struct Display {
    pub primary: Slot,
    pub secondary: Slot,
    pub current: Option<MediaInfo>,
    pub visible_override: bool,
    pub max_text_width: Option<f32>,
}

impl Display {
    pub fn new() -> Self {
        Self {
            primary: Slot::default(),
            secondary: Slot::default(),
            current: None,
            visible_override: true,
            max_text_width: None,
        }
    }

    pub fn on_media(
        &mut self,
        update: Option<MediaInfo>,
        settings: &Settings,
        fonts: &Fonts,
    ) -> bool {
        let progress_only = match (self.current.as_ref(), update.as_ref()) {
            (Some(existing), Some(incoming)) => {
                existing.title == incoming.title
                    && existing.artist == incoming.artist
                    && existing.album == incoming.album
                    && existing.player == incoming.player
                    && existing.status == incoming.status
                    && existing.duration_us == incoming.duration_us
            }
            _ => false,
        };
        if progress_only {
            if let Some(incoming) = update {
                return self.update_progress(
                    &incoming.player,
                    incoming.position_us,
                    incoming.duration_us,
                    incoming.playback_rate,
                    settings,
                    fonts,
                );
            }
        }

        let max_w = self.max_text_width;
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
            if !matches!(
                self.primary.state,
                SlotState::Disappearing | SlotState::Hidden
            ) {
                self.primary.set_state(SlotState::Disappearing);
                dirty = true;
            }
            if let Some(media) = update {
                if !matches!(
                    self.primary.state,
                    SlotState::Disappearing | SlotState::Hidden
                ) {
                    self.primary.set_content(media, settings, fonts, max_w);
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
        if !should_update
            && !settings.show_playback_status
            && status_changed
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

        if !matches!(
            self.primary.state,
            SlotState::Disappearing | SlotState::Hidden
        ) {
            if let Some(media) = update {
                self.primary.set_content(media, settings, fonts, max_w);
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
        let c = self.primary.tick_marquee(dt, settings);
        a || b || c
    }

    pub fn next_deadline(&self, settings: &Settings) -> Option<f64> {
        let a = self.primary.next_deadline(settings);
        let b = self.secondary.next_deadline(settings);
        let marquee = if settings.marquee.enabled
            && self.primary.state == SlotState::Visible
            && self.primary.marquee_overflow
        {
            Some(1.0 / 60.0)
        } else {
            None
        };
        match (a, b, marquee) {
            (Some(x), Some(y), Some(z)) => Some(x.min(y).min(z)),
            (Some(x), Some(y), None) => Some(x.min(y)),
            (Some(x), None, Some(z)) => Some(x.min(z)),
            (None, Some(y), Some(z)) => Some(y.min(z)),
            (Some(x), None, None) => Some(x),
            (None, Some(y), None) => Some(y),
            (None, None, Some(z)) => Some(z),
            (None, None, None) => None,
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

    pub fn set_max_text_width(
        &mut self,
        limit: Option<f32>,
        settings: &Settings,
        fonts: &Fonts,
    ) -> bool {
        let limit = limit.filter(|w| *w > 0.0);
        if self.max_text_width == limit {
            return false;
        }
        self.max_text_width = limit;
        let mut dirty = false;
        for slot in [&mut self.primary, &mut self.secondary] {
            if matches!(slot.state, SlotState::Hidden) {
                continue;
            }
            if slot.content.is_some() && slot.relayout(settings, fonts, limit, false) {
                dirty = true;
            }
        }
        dirty
    }

    pub fn update_progress(
        &mut self,
        player: &str,
        position_us: i64,
        duration_us: Option<i64>,
        playback_rate: f64,
        settings: &Settings,
        fonts: &Fonts,
    ) -> bool {
        let max_w = self.max_text_width;
        let position_us = position_us.max(0);
        let playback_rate = if playback_rate.is_finite() && playback_rate > 0.0 {
            playback_rate
        } else {
            1.0
        };
        let matches_player = |name: &str| player.is_empty() || name.eq_ignore_ascii_case(player);
        let duration_compatible = |known: Option<i64>| match (known, duration_us) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };

        let mut changed = false;
        if let Some(current) = self.current.as_mut() {
            if matches_player(&current.player) && duration_compatible(current.duration_us) {
                let new_duration = duration_us.or(current.duration_us);
                if current.position_us != position_us
                    || current.duration_us != new_duration
                    || current.playback_rate != playback_rate
                {
                    current.position_us = position_us;
                    current.duration_us = new_duration;
                    current.playback_rate = playback_rate;
                    changed = true;
                }
            }
        }

        let current_track = self.current.clone();
        for slot in [&mut self.primary, &mut self.secondary] {
            if matches!(slot.state, SlotState::Hidden) {
                continue;
            }
            let applies = match &slot.content {
                Some(content) => {
                    matches_player(&content.player)
                        && duration_compatible(content.duration_us)
                        && match &current_track {
                            Some(cur) => same_track(content, cur),
                            None => true,
                        }
                }
                None => false,
            };
            if applies
                && slot.set_progress(
                    position_us,
                    duration_us,
                    playback_rate,
                    settings,
                    fonts,
                    max_w,
                )
            {
                changed = true;
            }
        }
        changed
    }

    pub fn refresh_for_settings(&mut self, settings: &Settings, fonts: &Fonts) -> bool {
        let max_w = self.max_text_width;
        let mut dirty = false;
        if !matches!(
            self.primary.state,
            SlotState::Disappearing | SlotState::Hidden
        ) {
            if let Some(content) = self.current.clone() {
                self.primary.set_content(content, settings, fonts, max_w);
                dirty = true;
            }
        }
        if !matches!(
            self.secondary.state,
            SlotState::Disappearing | SlotState::Hidden
        ) {
            if let Some(content) = self.secondary.content.clone() {
                self.secondary.set_content(content, settings, fonts, max_w);
                dirty = true;
            }
        }
        dirty
    }

    pub fn toggle_visible(&mut self, settings: &Settings, fonts: &Fonts) -> bool {
        let max_w = self.max_text_width;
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
                    self.primary.set_content(content, settings, fonts, max_w);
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
            duration_us: None,
            position_us: 0,
            playback_rate: 1.0,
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
        assert_eq!(
            format_media(&media(), &s),
            "♪~\u{2009}\u{2009}\u{2009}Song Name"
        );
        s.show_playback_status = true;
        let mut paused = media();
        paused.status = PlaybackStatus::Paused;
        assert!(format_media(&paused, &s).starts_with("⏸~"));
    }

    #[test]
    fn custom_template_placeholders() {
        let s = Settings {
            format: "{player}: {title} [{album}] {artist} {status} {statusIcon}".into(),
            ..Settings::default()
        };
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

    #[test]
    fn progress_placeholders_format() {
        let s = Settings {
            format: "{elapsed}/{duration} {progress}".into(),
            ..Settings::default()
        };
        let mut m = media();
        m.position_us = 62_000_000;
        m.duration_us = Some(185_000_000);
        assert_eq!(format_media(&m, &s), "1:02/3:05 34%");

        m.position_us = 3_723_000_000;
        m.duration_us = Some(4_000_000_000);
        assert_eq!(format_media(&m, &s), "1:02:03/1:06:40 93%");

        m.position_us = -5;
        m.duration_us = None;
        assert_eq!(format_media(&m, &s), "0:00/0:00 0%");

        m.position_us = 500_000_000;
        m.duration_us = Some(100_000_000);
        assert!(format_media(&m, &s).ends_with("100%"));
    }

    #[test]
    fn truncates_text_with_ascii_ellipsis() {
        let fonts = Fonts::load().unwrap();
        let full = "A very long title that will not fit";
        let limit = fonts.measure("A very long") + fonts.measure("...");
        let cut = truncate_text(full, &fonts, limit);
        assert!(cut.ends_with("..."));
        assert!(cut.len() < full.len());
        assert!(fonts.measure(&cut) <= limit + 0.01);
        assert_eq!(truncate_text("short", &fonts, 10_000.0), "short");
        let tiny = truncate_text(full, &fonts, 0.0);
        assert!(fonts.measure(&tiny) <= 0.01);
    }

    #[test]
    fn marquee_offset_pauses_and_wraps() {
        assert_eq!(marquee_offset(0.0, 1.0, 30.0, 100.0, 20.0), 0.0);
        assert_eq!(marquee_offset(1.0, 1.0, 30.0, 100.0, 20.0), 0.0);
        let off = marquee_offset(2.0, 1.0, 30.0, 100.0, 20.0);
        assert!((off - 30.0).abs() < 0.01);
        let wrapped = marquee_offset(5.0, 1.0, 30.0, 100.0, 20.0);
        assert!(wrapped < 0.01);
    }

    #[test]
    fn progress_update_keeps_animation_state_and_reformats() {
        let fonts = Fonts::load().unwrap();
        let s = Settings {
            format: "{title} {elapsed}/{duration}".into(),
            ..Settings::default()
        };
        let mut m = media();
        m.duration_us = Some(120_000_000);
        let mut d = Display::new();
        d.on_media(Some(m), &s, &fonts);
        d.tick(1.3, &s);
        assert_eq!(d.primary.state, SlotState::Visible);
        d.tick(0.25, &s);
        let timer = d.primary.timer;
        let dirty = d.update_progress("spotify", 65_000_000, Some(120_000_000), 1.0, &s, &fonts);
        assert!(dirty);
        assert_eq!(d.primary.state, SlotState::Visible);
        assert_eq!(d.primary.timer, timer);
        assert!(d.primary.text.ends_with("1:05/2:00"));
        assert_eq!(d.current.as_ref().unwrap().position_us, 65_000_000);
    }

    #[test]
    fn progress_only_media_update_preserves_marquee() {
        let fonts = Fonts::load().unwrap();
        let mut s = Settings {
            format: "{title}".into(),
            ..Settings::default()
        };
        s.marquee.enabled = true;
        s.marquee.pause = 0.0;
        s.marquee.speed = 20.0;
        let mut m = media();
        m.title = "A very long title that definitely overflows the overlay".into();
        m.artist.clear();
        m.duration_us = Some(180_000_000);
        let mut d = Display::new();
        let limit = fonts.measure(&m.title) * 0.4;
        d.set_max_text_width(Some(limit), &s, &fonts);
        d.on_media(Some(m.clone()), &s, &fonts);
        d.tick(1.3, &s);
        assert_eq!(d.primary.state, SlotState::Visible);
        d.tick(0.25, &s);
        let timer = d.primary.marquee_timer;
        let offset = d.primary.marquee_offset;
        assert!(timer > 0.0);
        assert!(offset > 0.0);

        let mut updated = m.clone();
        updated.position_us = 42_000_000;
        let dirty = d.on_media(Some(updated), &s, &fonts);
        assert!(dirty);
        assert_eq!(d.primary.state, SlotState::Visible);
        assert_eq!(d.primary.marquee_timer, timer);
        assert_eq!(d.primary.marquee_offset, offset);
        assert_eq!(d.current.as_ref().unwrap().position_us, 42_000_000);

        let mut again = m;
        again.position_us = 42_000_000;
        assert!(!d.on_media(Some(again), &s, &fonts));
        assert_eq!(d.primary.marquee_timer, timer);
        assert_eq!(d.primary.marquee_offset, offset);
    }

    #[test]
    fn marquee_only_scrolls_while_visible() {
        let fonts = Fonts::load().unwrap();
        let mut s = Settings {
            format: "{title}".into(),
            ..Settings::default()
        };
        s.marquee.enabled = true;
        s.marquee.pause = 0.0;
        s.marquee.speed = 20.0;
        let mut m = media();
        m.title = "A very long title that definitely overflows the overlay".into();
        m.artist.clear();
        let mut d = Display::new();
        let limit = fonts.measure(&m.title) * 0.4;
        d.set_max_text_width(Some(limit), &s, &fonts);
        d.on_media(Some(m), &s, &fonts);
        // Still appearing: animation frames run but the marquee has not scrolled.
        assert_eq!(d.primary.marquee_offset, 0.0);
        assert_eq!(d.next_deadline(&s), Some(1.0 / 60.0));
        d.tick(1.3, &s);
        assert_eq!(d.primary.state, SlotState::Visible);
        assert!(d.primary.marquee_overflow);
        assert_eq!(d.primary.text_width, limit);
        assert_eq!(d.next_deadline(&s), Some(1.0 / 60.0));
        d.tick(0.25, &s);
        assert!(d.primary.marquee_offset > 0.0);
    }
}
