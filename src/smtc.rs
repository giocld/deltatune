use crate::display::{media_filter_passes, MediaInfo, PlaybackStatus};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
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

/// Known package families (lowercase prefixes before `_`/`!`) mapped to
/// friendly player names.
const KNOWN_PLAYERS: &[(&str, &str)] = &[
    ("microsoft.zunemusic", "media player"),
    ("microsoft.zunevideo", "movies & tv"),
    ("spotifyab.spotifymusic", "spotify"),
    ("appleinc.applemusicwin", "apple music"),
    ("microsoft.microsoftedge", "edge"),
    ("msedge", "edge"),
    ("chrome", "chrome"),
    ("308046b0af4a39cb", "firefox"),
    ("firefox", "firefox"),
    ("mozilla.firefox", "firefox"),
    ("brave", "brave"),
    ("vlc", "vlc"),
    ("videolan", "vlc"),
    ("foobar2000", "foobar2000"),
    ("aimp", "aimp"),
    ("musicbee", "musicbee"),
    ("tidal", "tidal"),
    ("deezer", "deezer"),
];

/// Strip a trailing `.exe` (case-insensitive) from `s`.
fn strip_exe(s: &str) -> &str {
    if s.len() >= 4
        && s.is_char_boundary(s.len() - 4)
        && s[s.len() - 4..].eq_ignore_ascii_case(".exe")
    {
        &s[..s.len() - 4]
    } else {
        s
    }
}

/// Turn a Windows app user model id into a short, lowercase player name.
pub fn friendly_player(aumid: &str) -> String {
    let base = aumid.split('!').next().unwrap_or(aumid);
    let last = base.rsplit(['\\', '/']).next().unwrap_or(base);
    let cleaned = strip_exe(last);
    let family = strip_exe(cleaned.split('_').next().unwrap_or(cleaned));
    let lower = family.to_ascii_lowercase();
    if let Some((_, friendly)) = KNOWN_PLAYERS
        .iter()
        .find(|(prefix, _)| lower.starts_with(prefix))
    {
        return (*friendly).to_string();
    }
    lower
}

const ASYNC_STATUS_STARTED: i32 = 0;
const ASYNC_TIMEOUT: Duration = Duration::from_secs(1);
const ASYNC_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Wait for a WinRT async operation with a bounded timeout. On timeout the
/// operation is cancelled and `None` is returned.
macro_rules! wait_async {
    ($op:expr) => {{
        let op = $op;
        let deadline = Instant::now() + ASYNC_TIMEOUT;
        loop {
            match op.Status() {
                Ok(status) if status.0 == ASYNC_STATUS_STARTED => {
                    if Instant::now() >= deadline {
                        let _ = op.Cancel();
                        break None;
                    }
                    std::thread::sleep(ASYNC_POLL_INTERVAL);
                }
                Ok(_) => break op.GetResults().ok(),
                Err(_) => break None,
            }
        }
    }};
}

fn read_hstring(getter: impl FnOnce() -> windows::core::Result<windows::core::HSTRING>) -> String {
    getter().map(|h| h.to_string_lossy()).unwrap_or_default()
}

/// Compute the playback position in microseconds from raw SMTC timeline
/// values (100 ns units) without trusting unset (<= 0) or future timestamps.
fn timeline_position_us(
    pos_100: i64,
    end_100: i64,
    last_updated_ft: i64,
    now_ft: i64,
    playing: bool,
    rate: f64,
) -> (i64, Option<i64>) {
    let duration_us = if end_100 > 0 {
        Some(end_100 / 10)
    } else {
        None
    };
    if pos_100 <= 0 && end_100 <= 0 {
        return (0, None);
    }
    let mut pos = (pos_100 / 10).max(0);
    if playing && last_updated_ft > 0 && last_updated_ft <= now_ft {
        let elapsed_us = (now_ft - last_updated_ft) / 10;
        let scaled = elapsed_us as f64 * rate;
        if scaled.is_finite() && scaled > 0.0 {
            pos = pos.saturating_add(scaled as i64);
        }
    }
    if let Some(d) = duration_us {
        pos = pos.clamp(0, d);
    }
    (pos.max(0), duration_us)
}

enum ReadOutcome {
    Ready(Snapshot),
    TimedOut,
    Unavailable,
}

fn read_session(session: &GlobalSystemMediaTransportControlsSession) -> ReadOutcome {
    let aumid = session
        .SourceAppUserModelId()
        .map(|h| h.to_string_lossy())
        .unwrap_or_default();
    let player = friendly_player(&aumid);
    let Ok(info) = session.GetPlaybackInfo() else {
        return ReadOutcome::Unavailable;
    };
    let Ok(raw_status) = info.PlaybackStatus() else {
        return ReadOutcome::Unavailable;
    };
    let status = if raw_status == WinStatus::Playing {
        PlaybackStatus::Playing
    } else if raw_status == WinStatus::Paused || raw_status == WinStatus::Changing {
        PlaybackStatus::Paused
    } else {
        PlaybackStatus::Stopped
    };
    let playback_rate = info
        .PlaybackRate()
        .ok()
        .and_then(|r| r.Value().ok())
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(1.0);

    let Ok(op) = session.TryGetMediaPropertiesAsync() else {
        return ReadOutcome::Unavailable;
    };
    let Some(media) = wait_async!(op) else {
        return ReadOutcome::TimedOut;
    };
    let title = read_hstring(|| media.Title());
    let artist = read_hstring(|| media.Artist());
    let album = read_hstring(|| media.AlbumTitle());

    let now_ft = now_filetime_100ns();
    let (position_us, duration_us) = if let Ok(timeline) = session.GetTimelineProperties() {
        let pos_100 = timeline.Position().map(|t| t.Duration).unwrap_or(0);
        let end_100 = timeline.EndTime().map(|t| t.Duration).unwrap_or(0);
        let last_100 = timeline
            .LastUpdatedTime()
            .map(|d| d.UniversalTime)
            .unwrap_or(0);
        timeline_position_us(
            pos_100,
            end_100,
            last_100,
            now_ft,
            status == PlaybackStatus::Playing,
            playback_rate,
        )
    } else {
        (0, None)
    };

    ReadOutcome::Ready(Snapshot {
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

fn normalize_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn matches_name(snapshot: &Snapshot, needle: &str) -> bool {
    let needle = normalize_name(needle);
    if needle.is_empty() {
        return false;
    }
    normalize_name(&snapshot.aumid).contains(&needle)
        || normalize_name(&snapshot.player).contains(&needle)
}

fn same_track(a: &Option<MediaInfo>, b: &Option<MediaInfo>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.title == b.title
                && a.artist == b.artist
                && a.album == b.album
                && a.player == b.player
                && a.status == b.status
                && a.duration_us == b.duration_us
        }
        _ => false,
    }
}

fn select_best<'a>(
    sessions: &'a [Snapshot],
    prefs: &PlayerPrefs,
    current_aumid: Option<&str>,
) -> Option<&'a Snapshot> {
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
                if score != best_score {
                    score > best_score
                } else {
                    let is_current = |s: &Snapshot| {
                        current_aumid
                            .is_some_and(|a| !a.is_empty() && a.eq_ignore_ascii_case(&s.aumid))
                    };
                    match (is_current(snapshot), is_current(best_snapshot)) {
                        (true, false) => true,
                        (false, true) => false,
                        _ => snapshot.aumid.as_str() > best_snapshot.aumid.as_str(),
                    }
                }
            }
        };
        if better {
            best = Some((snapshot, score));
        }
    }
    best.map(|(snapshot, _)| snapshot)
}

fn request_manager() -> windows::core::Result<GlobalSystemMediaTransportControlsSessionManager> {
    let op = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?;
    wait_async!(op).ok_or_else(|| {
        windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "SMTC request timed out")
    })
}

fn current_session_aumid(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<String> {
    manager
        .GetCurrentSession()
        .ok()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|h| h.to_string_lossy())
}

fn collect_sessions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    cache: &mut HashMap<String, Snapshot>,
) -> Vec<Snapshot> {
    let mut out = Vec::new();
    let Ok(list) = manager.GetSessions() else {
        return out;
    };
    let count = list.Size().unwrap_or(0);
    let mut live = Vec::new();
    for i in 0..count {
        if let Ok(session) = list.GetAt(i) {
            let aumid = session
                .SourceAppUserModelId()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            live.push((session, aumid));
        }
    }
    let live_aumids: Vec<&str> = live.iter().map(|(_, aumid)| aumid.as_str()).collect();
    cache.retain(|aumid, _| live_aumids.contains(&aumid.as_str()));
    for (session, aumid) in &live {
        match read_session(session) {
            ReadOutcome::Ready(snapshot) => {
                cache.insert(aumid.clone(), snapshot.clone());
                out.push(snapshot);
            }
            ReadOutcome::TimedOut => {
                if let Some(snapshot) = cache.get(aumid) {
                    out.push(snapshot.clone());
                }
            }
            ReadOutcome::Unavailable => {}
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

/// Match `subscribed` items against `live` items by equality, one-to-one.
/// Returns the indices into `subscribed` to remove and the indices into
/// `live` to add.
fn reconcile<T: PartialEq>(live: &[T], subscribed: &[T]) -> (Vec<usize>, Vec<usize>) {
    let mut subscribed_matched = vec![false; subscribed.len()];
    let mut live_matched = vec![false; live.len()];
    for (li, item) in live.iter().enumerate() {
        if let Some(si) =
            (0..subscribed.len()).find(|&si| !subscribed_matched[si] && &subscribed[si] == item)
        {
            subscribed_matched[si] = true;
            live_matched[li] = true;
        }
    }
    let to_remove = subscribed_matched
        .iter()
        .enumerate()
        .filter(|(_, matched)| !**matched)
        .map(|(i, _)| i)
        .collect();
    let to_add = live_matched
        .iter()
        .enumerate()
        .filter(|(_, matched)| !**matched)
        .map(|(i, _)| i)
        .collect();
    (to_remove, to_add)
}

/// Keep exactly one subscription per live session. A player that closes and
/// reopens gets a new session object with the same app id, so sessions are
/// compared by identity, not only by key.
fn sync_subscriptions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    subscribed: &mut Vec<Subscription>,
    notify: &std::sync::mpsc::Sender<()>,
) {
    let Ok(list) = manager.GetSessions() else {
        return;
    };
    let mut live = Vec::new();
    for i in 0..list.Size().unwrap_or(0) {
        if let Ok(session) = list.GetAt(i) {
            live.push(session);
        }
    }
    let existing: Vec<GlobalSystemMediaTransportControlsSession> =
        subscribed.iter().map(|sub| sub.session.clone()).collect();
    let (to_remove, to_add) = reconcile(&live, &existing);
    for &i in to_remove.iter().rev() {
        subscribed.remove(i);
    }
    for &i in &to_add {
        let session = live[i].clone();
        let tokens = subscribe_session(&session, notify);
        subscribed.push(Subscription { session, tokens });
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
    const MAX_BACKOFF: Duration = Duration::from_secs(30);
    let mut backoff = Duration::from_secs(1);
    let mut failed = false;
    let manager = loop {
        match request_manager() {
            Ok(m) => {
                if failed {
                    eprintln!("deltatune: SMTC available");
                }
                break m;
            }
            Err(e) => {
                if !failed {
                    eprintln!("deltatune: SMTC unavailable: {e} (retrying)");
                } else if backoff >= MAX_BACKOFF {
                    eprintln!(
                        "deltatune: SMTC unavailable: {e} (retrying every {}s)",
                        MAX_BACKOFF.as_secs()
                    );
                }
                failed = true;
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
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

    let mut subscribed: Vec<Subscription> = Vec::new();
    let mut cache: HashMap<String, Snapshot> = HashMap::new();
    let mut last_media: Option<Option<MediaInfo>> = None;

    loop {
        sync_subscriptions(&manager, &mut subscribed, &notify_tx);

        let snapshots = collect_sessions(&manager, &mut cache);
        let prefs_now = prefs.lock().unwrap().clone();
        let current_aumid = current_session_aumid(&manager);
        let best = select_best(&snapshots, &prefs_now, current_aumid.as_deref());
        let current: Option<MediaInfo> = best.map(|s| s.media());

        if !last_media
            .as_ref()
            .is_some_and(|last| same_track(last, &current))
        {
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
    let snapshots = collect_sessions(&manager, &mut HashMap::new());
    let current_aumid = current_session_aumid(&manager);
    Ok(select_best(&snapshots, prefs, current_aumid.as_deref()).map(|s| s.media()))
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
            "media player"
        );
        assert_eq!(
            friendly_player("Microsoft.ZuneVideo_8wekyb3d8bbwe!Microsoft.ZuneVideo"),
            "movies & tv"
        );
        assert_eq!(
            friendly_player("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            "spotify"
        );
        assert_eq!(
            friendly_player("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
            "apple music"
        );
        assert_eq!(friendly_player("MSEdge"), "edge");
        assert_eq!(
            friendly_player("Microsoft.MicrosoftEdge_8wekyb3d8bbwe!MicrosoftEdge"),
            "edge"
        );
        assert_eq!(friendly_player("Chrome"), "chrome");
        assert_eq!(friendly_player("308046B0AF4A39CB"), "firefox");
        assert_eq!(friendly_player("firefox.exe"), "firefox");
        assert_eq!(friendly_player("Mozilla.Firefox_abc123!Firefox"), "firefox");
        assert_eq!(
            friendly_player("BraveSoftware.BraveBrowser_abc!Brave"),
            "brave"
        );
        assert_eq!(friendly_player("vlc.exe"), "vlc");
        assert_eq!(friendly_player("foobar2000.exe"), "foobar2000");
        assert_eq!(friendly_player("AIMP.exe"), "aimp");
        assert_eq!(friendly_player("MusicBee.exe"), "musicbee");
        assert_eq!(friendly_player("TIDAL.exe"), "tidal");
        assert_eq!(friendly_player("Deezer.exe"), "deezer");
        assert_eq!(friendly_player("C:\\Apps\\MusicApp.exe"), "musicapp");
        assert_eq!(
            friendly_player("C:\\Users\\John_Doe\\Apps\\AIMP.exe"),
            "aimp"
        );
        assert_eq!(
            friendly_player("C:\\Program Files\\VideoLAN\\VLC\\vlc.exe"),
            "vlc"
        );
        assert_eq!(friendly_player("D:\\my_tools\\foo_bar.exe"), "foo");
        assert_eq!(friendly_player(""), "");
    }

    #[test]
    fn timeline_normal_extrapolation() {
        // 10 s position (100 ns units), 180 s duration, updated 10 s ago.
        let now = 1_000_000_000i64;
        let last = now - 10 * 10_000_000;
        let (pos, dur) =
            timeline_position_us(10 * 10_000_000, 180 * 10_000_000, last, now, true, 1.0);
        assert_eq!(pos, 20_000_000);
        assert_eq!(dur, Some(180_000_000));
    }

    #[test]
    fn timeline_paused_no_extrapolation() {
        let now = 1_000_000_000i64;
        let last = now - 10 * 10_000_000;
        let (pos, dur) =
            timeline_position_us(10 * 10_000_000, 180 * 10_000_000, last, now, false, 1.0);
        assert_eq!(pos, 10_000_000);
        assert_eq!(dur, Some(180_000_000));
    }

    #[test]
    fn timeline_rate_two() {
        let now = 1_000_000_000i64;
        let last = now - 10 * 10_000_000;
        let (pos, _) =
            timeline_position_us(10 * 10_000_000, 180 * 10_000_000, last, now, true, 2.0);
        assert_eq!(pos, 30_000_000);
    }

    #[test]
    fn timeline_unset_last_updated_no_extrapolation() {
        let now = 1_000_000_000i64;
        let (pos, dur) = timeline_position_us(10 * 10_000_000, 180 * 10_000_000, 0, now, true, 1.0);
        assert_eq!(pos, 10_000_000);
        assert_eq!(dur, Some(180_000_000));
    }

    #[test]
    fn timeline_future_last_updated_no_extrapolation() {
        let now = 1_000_000_000i64;
        let last = now + 5 * 10_000_000;
        let (pos, dur) =
            timeline_position_us(10 * 10_000_000, 180 * 10_000_000, last, now, true, 1.0);
        assert_eq!(pos, 10_000_000);
        assert_eq!(dur, Some(180_000_000));
    }

    #[test]
    fn timeline_clamps_to_duration() {
        let now = 10_000_000_000i64;
        let last = now - 500 * 10_000_000;
        let (pos, dur) =
            timeline_position_us(10 * 10_000_000, 180 * 10_000_000, last, now, true, 1.0);
        assert_eq!(pos, 180_000_000);
        assert_eq!(dur, Some(180_000_000));
    }

    #[test]
    fn timeline_zero_end_gives_none_duration() {
        let now = 1_000_000_000i64;
        let last = now - 10 * 10_000_000;
        let (pos, dur) = timeline_position_us(0, 0, last, now, true, 1.0);
        assert_eq!(pos, 0);
        assert_eq!(dur, None);
        let (pos, dur) = timeline_position_us(10 * 10_000_000, 0, last, now, true, 1.0);
        assert_eq!(pos, 20_000_000);
        assert_eq!(dur, None);
    }

    #[test]
    fn reconcile_subscriptions_matches_by_identity() {
        // Live sessions [1, 2] vs subscribed [1, 3]: drop 3, add 2.
        let (remove, add) = reconcile(&[1, 2], &[1, 3]);
        assert_eq!(remove, vec![1]);
        assert_eq!(add, vec![1]);

        // Same app appearing twice in the live list: only the new one is added.
        let (remove, add) = reconcile(&["app", "app"], &["app"]);
        assert!(remove.is_empty());
        assert_eq!(add, vec![1]);

        // Duplicate in subscribed: the extra one is removed.
        let (remove, add) = reconcile(&["app"], &["app", "app"]);
        assert_eq!(remove, vec![1]);
        assert!(add.is_empty());

        // Identical lists: no churn.
        let (remove, add) = reconcile(&[1, 2, 3], &[1, 2, 3]);
        assert!(remove.is_empty());
        assert!(add.is_empty());

        // Empty subscribed: add all.
        let (remove, add) = reconcile(&[4, 5], &[]);
        assert!(remove.is_empty());
        assert_eq!(add, vec![0, 1]);
    }

    #[test]
    fn prefs_match_friendly_and_raw_names_ignoring_spaces() {
        let snap = snapshot(
            "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic",
            PlaybackStatus::Playing,
            "Song",
        );
        assert!(matches_name(&snap, "media player"));
        assert!(matches_name(&snap, "mediaplayer"));
        assert!(matches_name(&snap, "MEDIA PLAYER"));
        assert!(matches_name(&snap, "microsoft.zunemusic"));
        assert!(!matches_name(&snap, "spotify"));
        assert!(!matches_name(&snap, ""));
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
        assert_eq!(
            select_best(&sessions, &prefs, None).unwrap().title,
            "Playing"
        );

        let ignore = PlayerPrefs {
            ignore: vec!["chrome".into()],
            ..PlayerPrefs::default()
        };
        assert_eq!(
            select_best(&sessions, &ignore, None).unwrap().title,
            "Paused"
        );

        sessions[0].status = PlaybackStatus::Playing;
        sessions[0].title = "Spotify".into();
        let prefer = PlayerPrefs {
            preferred: vec!["spotify".into()],
            ..PlayerPrefs::default()
        };
        assert_eq!(
            select_best(&sessions, &prefer, None).unwrap().title,
            "Spotify"
        );
    }

    #[test]
    fn tie_break_prefers_current_session() {
        let sessions = vec![
            snapshot("aaa", PlaybackStatus::Playing, "A"),
            snapshot("zzz", PlaybackStatus::Playing, "Z"),
        ];
        let prefs = PlayerPrefs::default();
        assert_eq!(select_best(&sessions, &prefs, None).unwrap().title, "Z");
        assert_eq!(
            select_best(&sessions, &prefs, Some("aaa")).unwrap().title,
            "A"
        );
        assert_eq!(
            select_best(&sessions, &prefs, Some("other")).unwrap().title,
            "Z"
        );
    }

    #[test]
    fn same_track_ignores_progress_fields() {
        let media = snapshot("spotify", PlaybackStatus::Playing, "Song").media();
        let mut progressed = media.clone();
        progressed.position_us = 42_000_000;
        progressed.playback_rate = 1.5;
        assert!(same_track(&Some(media.clone()), &Some(progressed.clone())));
        assert!(same_track(&None, &None));
        assert!(!same_track(&Some(media.clone()), &None));
        assert!(!same_track(&None, &Some(media.clone())));

        let mut other = media.clone();
        other.title = "Other".into();
        assert!(!same_track(&Some(media.clone()), &Some(other)));

        let mut paused = media.clone();
        paused.status = PlaybackStatus::Paused;
        assert!(!same_track(&Some(media.clone()), &Some(paused)));

        let mut duration = media.clone();
        duration.duration_us = Some(1);
        assert!(!same_track(&Some(media), &Some(duration)));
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
        assert!(select_best(&sessions, &PlayerPrefs::default(), None).is_none());
    }
}
