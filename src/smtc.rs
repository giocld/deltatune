use crate::display::{media_filter_passes, MediaInfo, PlaybackStatus};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as WinStatus,
    MediaPropertiesChangedEventArgs, PlaybackInfoChangedEventArgs,
    TimelinePropertiesChangedEventArgs,
};

#[derive(Clone, Debug, Default)]
pub struct PlayerPrefs {
    pub preferred: Vec<String>,
    pub ignore: Vec<String>,
}

pub type SharedPrefs = Arc<Mutex<PlayerPrefs>>;

#[derive(Clone, Debug)]
pub struct ProgressInfo {
    pub player: String,
    pub position_us: i64,
    pub duration_us: Option<i64>,
    pub playback_rate: f64,
}

#[derive(Clone, Debug)]
pub enum BackendEvent {
    Media(Option<MediaInfo>),
    Progress(ProgressInfo),
}

#[derive(Clone, Debug)]
struct Snapshot {
    aumid: String,
    player: String,
    title: String,
    artist: String,
    album: String,
    status: PlaybackStatus,
    duration_us: Option<i64>,
    position_us: i64,
    playback_rate: f64,
}

impl Snapshot {
    fn media(&self) -> MediaInfo {
        MediaInfo {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            player: self.player.clone(),
            status: self.status,
            duration_us: self.duration_us,
            position_us: self.position_us,
            playback_rate: self.playback_rate,
        }
    }
}

pub fn new_prefs_handle() -> SharedPrefs {
    Arc::new(Mutex::new(PlayerPrefs::default()))
}

fn com_init() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
}

fn now_filetime_100ns() -> i64 {
    const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    EPOCH_DIFF_100NS + (now.as_secs() as i64) * 10_000_000 + (now.subsec_nanos() as i64) / 100
}

/// Turn a Windows app user model id into a short, lowercase player name.
pub fn friendly_player(aumid: &str) -> String {
    let base = aumid.split('!').next().unwrap_or(aumid);
    let lower = base.to_ascii_lowercase();
    let without_exe = match lower.find(".exe") {
        Some(idx) => &base[..idx],
        None => base,
    };
    let trimmed = without_exe.split('_').next().unwrap_or(without_exe);
    let name = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    name.trim().to_ascii_lowercase()
}

fn read_hstring(getter: impl FnOnce() -> windows::core::Result<windows::core::HSTRING>) -> String {
    getter().map(|h| h.to_string_lossy()).unwrap_or_default()
}

fn read_session(
    session: &GlobalSystemMediaTransportControlsSession,
    now_ft: i64,
) -> Option<Snapshot> {
    let aumid = session
        .SourceAppUserModelId()
        .map(|h| h.to_string_lossy())
        .unwrap_or_default();
    let player = friendly_player(&aumid);
    let info = session.GetPlaybackInfo().ok()?;
    let raw_status = info.PlaybackStatus().ok()?;
    let status = if raw_status == WinStatus::Playing {
        PlaybackStatus::Playing
    } else if raw_status == WinStatus::Paused {
        PlaybackStatus::Paused
    } else if raw_status == WinStatus::Stopped
        || raw_status == WinStatus::Closed
        || raw_status == WinStatus::Opened
    {
        PlaybackStatus::Stopped
    } else {
        PlaybackStatus::Playing
    };
    let playback_rate = info
        .PlaybackRate()
        .ok()
        .and_then(|r| r.Value().ok())
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(1.0);

    let media = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let title = read_hstring(|| media.Title());
    let artist = read_hstring(|| media.Artist());
    let album = read_hstring(|| media.AlbumTitle());

    let mut position_us = 0i64;
    let mut duration_us = None;
    if let Ok(timeline) = session.GetTimelineProperties() {
        let pos_100 = timeline.Position().map(|t| t.Duration).unwrap_or(0);
        let end_100 = timeline.EndTime().map(|t| t.Duration).unwrap_or(0);
        let last_100 = timeline
            .LastUpdatedTime()
            .map(|d| d.UniversalTime)
            .unwrap_or(now_ft);
        if end_100 > 0 {
            duration_us = Some(end_100 / 10);
        }
        let mut pos = pos_100 / 10;
        if status == PlaybackStatus::Playing {
            let elapsed_100 = (now_ft - last_100).max(0);
            let elapsed_us = elapsed_100 / 10;
            pos += (elapsed_us as f64 * playback_rate) as i64;
        }
        if let Some(d) = duration_us {
            pos = pos.clamp(0, d);
        }
        position_us = pos.max(0);
    }

    Some(Snapshot {
        aumid,
        player,
        title,
        artist,
        album,
        status,
        duration_us,
        position_us,
        playback_rate,
    })
}

fn matches_name(snapshot: &Snapshot, needle: &str) -> bool {
    let needle = needle.to_lowercase();
    snapshot.aumid.to_lowercase().contains(&needle) || snapshot.player.contains(&needle)
}

fn select_best<'a>(sessions: &'a [Snapshot], prefs: &PlayerPrefs) -> Option<&'a Snapshot> {
    let mut best: Option<(&Snapshot, i32)> = None;
    for snapshot in sessions {
        if prefs
            .ignore
            .iter()
            .any(|ig| !ig.is_empty() && matches_name(snapshot, ig))
        {
            continue;
        }
        let media = snapshot.media();
        if !media_filter_passes(&media) {
            continue;
        }
        let base = match snapshot.status {
            PlaybackStatus::Playing => 1000,
            PlaybackStatus::Paused => 500,
            PlaybackStatus::Stopped => 0,
        };
        let pref_idx = prefs
            .preferred
            .iter()
            .position(|p| !p.is_empty() && matches_name(snapshot, p))
            .map(|i| i.min(100) as i32)
            .unwrap_or(100);
        let score = base + (100 - pref_idx);
        let better = match best {
            None => true,
            Some((best_snapshot, best_score)) => {
                score > best_score
                    || (score == best_score
                        && snapshot.aumid.as_str() > best_snapshot.aumid.as_str())
            }
        };
        if better {
            best = Some((snapshot, score));
        }
    }
    best.map(|(snapshot, _)| snapshot)
}

fn request_manager() -> windows::core::Result<GlobalSystemMediaTransportControlsSessionManager> {
    GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()
}

fn collect_sessions(manager: &GlobalSystemMediaTransportControlsSessionManager) -> Vec<Snapshot> {
    let mut out = Vec::new();
    let Ok(list) = manager.GetSessions() else {
        return out;
    };
    let count = list.Size().unwrap_or(0);
    let now_ft = now_filetime_100ns();
    for i in 0..count {
        if let Ok(session) = list.GetAt(i) {
            if let Some(snapshot) = read_session(&session, now_ft) {
                out.push(snapshot);
            }
        }
    }
    out
}

/// A session we registered change handlers on, with the tokens needed to
/// unregister them when the session goes away.
struct Subscription {
    session: GlobalSystemMediaTransportControlsSession,
    tokens: [Option<i64>; 3],
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let [media, playback, timeline] = self.tokens;
        if let Some(t) = media {
            let _ = self.session.RemoveMediaPropertiesChanged(t);
        }
        if let Some(t) = playback {
            let _ = self.session.RemovePlaybackInfoChanged(t);
        }
        if let Some(t) = timeline {
            let _ = self.session.RemoveTimelinePropertiesChanged(t);
        }
    }
}

/// Keep exactly one subscription per live session. A player that closes and
/// reopens gets a new session object with the same app id, so sessions are
/// compared by identity, not only by key.
fn sync_subscriptions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    subscribed: &mut HashMap<String, Subscription>,
    notify: &std::sync::mpsc::Sender<()>,
) {
    let Ok(list) = manager.GetSessions() else {
        return;
    };
    let mut live: HashMap<String, GlobalSystemMediaTransportControlsSession> = HashMap::new();
    for i in 0..list.Size().unwrap_or(0) {
        if let Ok(session) = list.GetAt(i) {
            let key = session
                .SourceAppUserModelId()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            live.insert(key, session);
        }
    }
    subscribed.retain(|key, sub| live.get(key) == Some(&sub.session));
    for (key, session) in live {
        if let std::collections::hash_map::Entry::Vacant(slot) = subscribed.entry(key) {
            let tokens = subscribe_session(&session, notify);
            slot.insert(Subscription { session, tokens });
        }
    }
}

fn subscribe_session(
    session: &GlobalSystemMediaTransportControlsSession,
    notify: &std::sync::mpsc::Sender<()>,
) -> [Option<i64>; 3] {
    let tx = notify.clone();
    let media = session.MediaPropertiesChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSession,
        MediaPropertiesChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx.send(());
        Ok(())
    }));
    let tx = notify.clone();
    let playback = session.PlaybackInfoChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSession,
        PlaybackInfoChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx.send(());
        Ok(())
    }));
    let tx = notify.clone();
    let timeline = session.TimelinePropertiesChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSession,
        TimelinePropertiesChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx.send(());
        Ok(())
    }));
    [media.ok(), playback.ok(), timeline.ok()]
}

/// Spawn the SMTC worker. Returns a channel the caller can use to wake the worker
/// (for example after player preferences changed).
pub fn spawn(
    prefs: SharedPrefs,
    events_tx: async_channel::Sender<BackendEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> std::sync::mpsc::Sender<()> {
    let (notify_tx, notify_rx) = std::sync::mpsc::channel::<()>();
    let thread_notify = notify_tx.clone();
    let _ = std::thread::Builder::new()
        .name("smtc".into())
        .spawn(move || worker_main(prefs, events_tx, wake, thread_notify, notify_rx));
    notify_tx
}

fn worker_main(
    prefs: SharedPrefs,
    events_tx: async_channel::Sender<BackendEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
    notify_tx: std::sync::mpsc::Sender<()>,
    notify_rx: std::sync::mpsc::Receiver<()>,
) {
    com_init();
    let manager = loop {
        match request_manager() {
            Ok(m) => break m,
            Err(e) => {
                eprintln!("deltatune: SMTC unavailable: {e} (retrying)");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    };

    let tx = notify_tx.clone();
    let _ = manager.CurrentSessionChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        windows::Media::Control::CurrentSessionChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx.send(());
        Ok(())
    }));
    let tx = notify_tx.clone();
    let _ = manager.SessionsChanged(&TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        windows::Media::Control::SessionsChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx.send(());
        Ok(())
    }));

    let mut subscribed: HashMap<String, Subscription> = HashMap::new();
    let mut last_media: Option<Option<MediaInfo>> = None;

    loop {
        sync_subscriptions(&manager, &mut subscribed, &notify_tx);

        let snapshots = collect_sessions(&manager);
        let prefs_now = prefs.lock().unwrap().clone();
        let best = select_best(&snapshots, &prefs_now);
        let current: Option<MediaInfo> = best.map(|s| s.media());

        if last_media.as_ref() != Some(&current) {
            last_media = Some(current.clone());
            let _ = events_tx.send_blocking(BackendEvent::Media(current.clone()));
            wake();
        }
        if let Some(media) = current.as_ref() {
            let _ = events_tx.send_blocking(BackendEvent::Progress(ProgressInfo {
                player: media.player.clone(),
                position_us: media.position_us,
                duration_us: media.duration_us,
                playback_rate: media.playback_rate,
            }));
            wake();
        }

        let playing = current
            .as_ref()
            .is_some_and(|m| m.status == PlaybackStatus::Playing);
        let wait = if playing {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(2)
        };
        // Sleep until a change event arrives or the poll interval elapses;
        // coalesce bursts of events into a single refresh.
        match notify_rx.recv_timeout(wait) {
            Ok(()) => while notify_rx.try_recv().is_ok() {},
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

pub fn list_players() -> Result<Vec<String>, String> {
    com_init();
    let manager = request_manager().map_err(|e| format!("SMTC unavailable: {e}"))?;
    let list = manager
        .GetSessions()
        .map_err(|e| format!("cannot list SMTC sessions: {e}"))?;
    let count = list.Size().map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for i in 0..count {
        if let Ok(session) = list.GetAt(i) {
            if let Ok(aumid) = session.SourceAppUserModelId() {
                let name = friendly_player(&aumid.to_string_lossy());
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    Ok(names)
}

/// One-shot, blocking query for the best current SMTC session.
pub fn current_media(prefs: &PlayerPrefs) -> Result<Option<MediaInfo>, String> {
    com_init();
    let manager = request_manager().map_err(|e| format!("SMTC unavailable: {e}"))?;
    let snapshots = collect_sessions(&manager);
    Ok(select_best(&snapshots, prefs).map(|s| s.media()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friendly_player_names() {
        assert_eq!(
            friendly_player("Spotify.exe_spotify.exe!Spotify"),
            "spotify"
        );
        assert_eq!(
            friendly_player("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            "microsoft.zunemusic"
        );
        assert_eq!(friendly_player("C:\\Apps\\MusicApp.exe"), "musicapp");
        assert_eq!(friendly_player(""), "");
    }

    fn snapshot(aumid: &str, status: PlaybackStatus, title: &str) -> Snapshot {
        Snapshot {
            aumid: aumid.into(),
            player: friendly_player(aumid),
            title: title.into(),
            artist: "Artist".into(),
            album: "Album".into(),
            status,
            duration_us: Some(180_000_000),
            position_us: 0,
            playback_rate: 1.0,
        }
    }

    #[test]
    fn selects_playing_then_preferred_then_ignored() {
        let mut sessions = vec![
            snapshot(
                "Spotify.exe_spotify.exe!Spotify",
                PlaybackStatus::Paused,
                "Paused",
            ),
            snapshot(
                "chrome.exe_chrome.exe!Chrome",
                PlaybackStatus::Playing,
                "Playing",
            ),
        ];
        let prefs = PlayerPrefs::default();
        assert_eq!(select_best(&sessions, &prefs).unwrap().title, "Playing");

        let ignore = PlayerPrefs {
            ignore: vec!["chrome".into()],
            ..PlayerPrefs::default()
        };
        assert_eq!(select_best(&sessions, &ignore).unwrap().title, "Paused");

        sessions[0].status = PlaybackStatus::Playing;
        sessions[0].title = "Spotify".into();
        let prefer = PlayerPrefs {
            preferred: vec!["spotify".into()],
            ..PlayerPrefs::default()
        };
        assert_eq!(select_best(&sessions, &prefer).unwrap().title, "Spotify");
    }

    #[test]
    fn ignores_empty_media() {
        let sessions = vec![Snapshot {
            aumid: "empty".into(),
            player: "empty".into(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            status: PlaybackStatus::Playing,
            duration_us: None,
            position_us: 0,
            playback_rate: 1.0,
        }];
        assert!(select_best(&sessions, &PlayerPrefs::default()).is_none());
    }
}
