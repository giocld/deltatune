use crate::display::{media_filter_passes, MediaInfo, PlaybackStatus};
use futures_lite::StreamExt;
use futures_util::future::{select, Either};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::message::Type as MessageType;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MatchRule, Message, MessageStream};

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const PLAYER_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

#[derive(Clone, Debug, Default)]
pub struct PlayerPrefs {
    pub preferred: Vec<String>,
    pub ignore: Vec<String>,
}

type SharedPrefs = Arc<Mutex<PlayerPrefs>>;

#[derive(Clone, Debug)]
pub struct ProgressInfo {
    pub player: String,
    pub position_us: i64,
    pub duration_us: Option<i64>,
    pub playback_rate: f64,
}

#[derive(Clone, Debug)]
pub enum MediaEvent {
    Media(Option<MediaInfo>),
    Progress(ProgressInfo),
}

#[derive(Clone, Copy, Debug)]
pub enum WorkerCmd {
    GetProgress,
}

#[derive(Clone, Debug, Default)]
struct Player {
    unique_owner: String,
    player: String,
    status: PlaybackStatus,
    title: String,
    artist: String,
    album: String,
    duration_us: Option<i64>,
}

impl Player {
    fn media(&self) -> MediaInfo {
        MediaInfo {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            player: self.player.clone(),
            status: self.status,
            duration_us: self.duration_us,
            position_us: 0,
            playback_rate: 1.0,
        }
    }

    fn apply_properties(&mut self, changed: &HashMap<String, OwnedValue>) {
        if let Some(status) = changed.get("PlaybackStatus") {
            if let Ok(s) = String::try_from(status.clone()) {
                self.status = match s.as_str() {
                    "Playing" => PlaybackStatus::Playing,
                    "Paused" => PlaybackStatus::Paused,
                    _ => PlaybackStatus::Stopped,
                };
            }
        }
        if let Some(metadata) = changed.get("Metadata") {
            if let Ok(dict) = HashMap::<String, OwnedValue>::try_from(metadata.clone()) {
                if let Some(title) = dict.get("xesam:title") {
                    if let Ok(title) = String::try_from(title.clone()) {
                        self.title = title;
                    }
                }
                if let Some(artist) = dict.get("xesam:artist") {
                    if let Ok(single) = String::try_from(artist.clone()) {
                        self.artist = single;
                    } else if let Ok(list) = Vec::<String>::try_from(artist.clone()) {
                        self.artist = list.join(", ");
                    }
                }
                if let Some(album) = dict.get("xesam:album") {
                    if let Ok(album) = String::try_from(album.clone()) {
                        self.album = album;
                    }
                }
                if let Some(len) = dict.get("mpris:length") {
                    let parsed = i64::try_from(len.clone()).ok().or_else(|| {
                        u64::try_from(len.clone())
                            .ok()
                            .map(|v| v.min(i64::MAX as u64) as i64)
                    });
                    if let Some(d) = parsed {
                        self.duration_us = (d > 0).then_some(d);
                    }
                }
            }
        }
    }
}

struct Worker {
    conn: Connection,
    players: HashMap<String, Player>,
    prefs: SharedPrefs,
    tx: calloop::channel::Sender<MediaEvent>,
    last_sent: Option<Option<MediaInfo>>,
}

impl Worker {
    async fn attach_player(&mut self, name: &str, unique_owner: String) {
        let short = name.strip_prefix(MPRIS_PREFIX).unwrap_or(name);
        let player_name = short.split('.').next().unwrap_or(short).to_string();
        let mut player = Player {
            unique_owner,
            player: player_name,
            ..Player::default()
        };
        if let Ok(reply) = self
            .conn
            .call_method(
                Some(name),
                PLAYER_PATH,
                Some(PROPS_IFACE),
                "GetAll",
                &(PLAYER_IFACE,),
            )
            .await
        {
            if let Ok(props) = reply.body().deserialize::<HashMap<String, OwnedValue>>() {
                player.apply_properties(&props);
            }
        }
        self.players.insert(name.to_string(), player);
    }

    fn evaluate(&mut self) {
        let prefs = self.prefs.lock().unwrap().clone();
        let current = select_best(&self.players, &prefs);
        if self.last_sent.as_ref() != Some(&current) {
            self.last_sent = Some(current.clone());
            let _ = self.tx.send(MediaEvent::Media(current));
        }
    }

    async fn report_progress(&mut self) {
        let prefs = self.prefs.lock().unwrap().clone();
        let Some((service, player, _)) = select_best_player(&self.players, &prefs) else {
            return;
        };
        let service = service.to_string();
        let player_name = player.player.clone();
        let duration_us = player.duration_us;
        let position_us = get_property::<i64>(&self.conn, &service, "Position")
            .await
            .unwrap_or(0)
            .max(0);
        let playback_rate = get_property::<f64>(&self.conn, &service, "Rate")
            .await
            .unwrap_or(1.0);
        let _ = self.tx.send(MediaEvent::Progress(ProgressInfo {
            player: player_name,
            position_us,
            duration_us,
            playback_rate,
        }));
    }
}

async fn get_property<T>(conn: &Connection, service: &str, property: &str) -> Option<T>
where
    T: TryFrom<OwnedValue>,
{
    let reply = conn
        .call_method(
            Some(service),
            PLAYER_PATH,
            Some(PROPS_IFACE),
            "Get",
            &(PLAYER_IFACE, property),
        )
        .await
        .ok()?;
    let value: OwnedValue = reply.body().deserialize().ok()?;
    T::try_from(value).ok()
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn select_best(players: &HashMap<String, Player>, prefs: &PlayerPrefs) -> Option<MediaInfo> {
    select_best_player(players, prefs).map(|(_, p, _)| p.media())
}

fn select_best_player<'a>(
    players: &'a HashMap<String, Player>,
    prefs: &PlayerPrefs,
) -> Option<(&'a str, &'a Player, i32)> {
    let mut best: Option<(&str, &Player, i32)> = None;
    for (name, player) in players {
        if prefs
            .ignore
            .iter()
            .any(|ig| !ig.is_empty() && contains_ci(name, ig))
        {
            continue;
        }
        let media = player.media();
        if !media_filter_passes(&media) {
            continue;
        }
        let base = match player.status {
            PlaybackStatus::Playing => 1000,
            PlaybackStatus::Paused => 500,
            PlaybackStatus::Stopped => 0,
        };
        let pref_idx = prefs
            .preferred
            .iter()
            .position(|p| !p.is_empty() && contains_ci(name, p))
            .map(|i| i.min(100) as i32)
            .unwrap_or(100);
        let score = base + (100 - pref_idx);
        let better = match best {
            None => true,
            Some((best_name, _, best_score)) => {
                score > best_score || (score == best_score && name.as_str() > best_name)
            }
        };
        if better {
            best = Some((name, player, score));
        }
    }
    best
}

async fn worker_main(
    conn: Connection,
    prefs: SharedPrefs,
    tx: calloop::channel::Sender<MediaEvent>,
    prefs_rx: async_channel::Receiver<()>,
    cmd_rx: async_channel::Receiver<WorkerCmd>,
) -> Result<(), String> {
    let mut worker = Worker {
        conn: conn.clone(),
        players: HashMap::new(),
        prefs,
        tx,
        last_sent: None,
    };

    let names_rule = match build_names_rule() {
        Ok(rule) => rule,
        Err(e) => return Err(format!("failed to build NameOwnerChanged rule: {e}")),
    };
    let props_rule = match build_props_rule() {
        Ok(rule) => rule,
        Err(e) => return Err(format!("failed to build PropertiesChanged rule: {e}")),
    };

    let mut name_stream = match MessageStream::for_match_rule(names_rule, &conn, Some(64)).await {
        Ok(s) => s,
        Err(e) => return Err(format!("failed to watch MPRIS name owners: {e}")),
    };
    let mut props_stream = match MessageStream::for_match_rule(props_rule, &conn, Some(256)).await {
        Ok(s) => s,
        Err(e) => return Err(format!("failed to watch MPRIS properties: {e}")),
    };

    let reply = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .await
        .map_err(|e| format!("failed to list MPRIS names: {e}"))?;
    let names: Vec<String> = reply
        .body()
        .deserialize()
        .map_err(|e| format!("failed to decode MPRIS names: {e}"))?;
    for name in names.into_iter().filter(|n| n.starts_with(MPRIS_PREFIX)) {
        let owner = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetNameOwner",
                &(name.as_str(),),
            )
            .await
            .ok()
            .and_then(|r| r.body().deserialize::<String>().ok());
        if let Some(owner) = owner {
            worker.attach_player(&name, owner).await;
        }
    }
    worker.evaluate();

    loop {
        let mut names_next = Box::pin(name_stream.next());
        let mut props_next = Box::pin(props_stream.next());
        let mut prefs_next = Box::pin(prefs_rx.recv());
        let mut cmd_next = Box::pin(cmd_rx.recv());
        let event = select(
            select(names_next.as_mut(), props_next.as_mut()),
            select(prefs_next.as_mut(), cmd_next.as_mut()),
        )
        .await;
        match event {
            Either::Left((Either::Left((Some(Ok(msg)), _)), _)) => {
                if let Err(e) = handle_name_signal(&mut worker, &msg).await {
                    eprintln!("deltatune: MPRIS name signal error: {e}");
                }
            }
            Either::Left((Either::Left((Some(Err(e)), _)), _)) => {
                return Err(format!("NameOwnerChanged stream error: {e}"));
            }
            Either::Left((Either::Left((None, _)), _)) => {
                return Err("NameOwnerChanged stream ended".into());
            }
            Either::Left((Either::Right((Some(Ok(msg)), _)), _)) => {
                if let Err(e) = handle_props_signal(&mut worker, &msg).await {
                    eprintln!("deltatune: MPRIS properties signal error: {e}");
                }
            }
            Either::Left((Either::Right((Some(Err(e)), _)), _)) => {
                return Err(format!("PropertiesChanged stream error: {e}"));
            }
            Either::Left((Either::Right((None, _)), _)) => {
                return Err("PropertiesChanged stream ended".into());
            }
            Either::Right((Either::Left((Ok(()), _)), _)) => {}
            Either::Right((Either::Right((Ok(WorkerCmd::GetProgress), _)), _)) => {
                worker.report_progress().await;
            }
            Either::Right((Either::Left((Err(_), _)), _)) => return Ok(()),
            Either::Right((Either::Right((Err(_), _)), _)) => return Ok(()),
        }
        worker.evaluate();
    }
}

fn build_names_rule() -> zbus::Result<MatchRule<'static>> {
    let b = MatchRule::builder().msg_type(MessageType::Signal);
    let b = b.sender("org.freedesktop.DBus")?;
    let b = b.interface("org.freedesktop.DBus")?;
    let b = b.member("NameOwnerChanged")?;
    let b = b.arg0ns(MPRIS_PREFIX.trim_end_matches('.'))?;
    Ok(b.build())
}

fn build_props_rule() -> zbus::Result<MatchRule<'static>> {
    let b = MatchRule::builder().msg_type(MessageType::Signal);
    let b = b.interface(PROPS_IFACE)?;
    let b = b.member("PropertiesChanged")?;
    let b = b.path(PLAYER_PATH)?;
    let b = b.arg(0, PLAYER_IFACE)?;
    Ok(b.build())
}

async fn handle_name_signal(worker: &mut Worker, msg: &Message) -> zbus::Result<()> {
    let (name, _old_owner, new_owner): (String, String, String) = msg.body().deserialize()?;
    if !name.starts_with(MPRIS_PREFIX) {
        return Ok(());
    }
    if new_owner.is_empty() {
        worker.players.remove(&name);
    } else {
        worker.players.remove(&name);
        worker.attach_player(&name, new_owner).await;
    }
    Ok(())
}

async fn refresh_player(worker: &mut Worker, name: &str) -> zbus::Result<()> {
    let reply = worker
        .conn
        .call_method(
            Some(name),
            PLAYER_PATH,
            Some(PROPS_IFACE),
            "GetAll",
            &(PLAYER_IFACE,),
        )
        .await?;
    let props: HashMap<String, OwnedValue> = reply.body().deserialize()?;
    if let Some(player) = worker.players.get_mut(name) {
        player.apply_properties(&props);
    }
    Ok(())
}

async fn handle_props_signal(worker: &mut Worker, msg: &Message) -> zbus::Result<()> {
    let sender = msg
        .header()
        .sender()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let (_iface, changed, invalidated): (String, HashMap<String, OwnedValue>, Vec<String>) =
        msg.body().deserialize()?;
    let needs_refresh = invalidated
        .iter()
        .any(|p| p == "PlaybackStatus" || p == "Metadata");
    let matching: Vec<String> = worker
        .players
        .iter()
        .filter(|(_, player)| player.unique_owner == sender)
        .map(|(name, _)| name.clone())
        .collect();
    for name in matching {
        if let Some(player) = worker.players.get_mut(&name) {
            player.apply_properties(&changed);
        }
        if needs_refresh {
            if let Err(e) = refresh_player(worker, &name).await {
                eprintln!("deltatune: failed to refresh MPRIS player {name}: {e}");
            }
        }
    }
    Ok(())
}

pub fn spawn(
    prefs: SharedPrefs,
    tx: calloop::channel::Sender<MediaEvent>,
) -> (async_channel::Sender<()>, async_channel::Sender<WorkerCmd>) {
    let (prefs_tx, prefs_rx) = async_channel::unbounded::<()>();
    let (cmd_tx, cmd_rx) = async_channel::unbounded::<WorkerCmd>();
    let builder = std::thread::Builder::new().name("mpris".into());
    let _ = builder.spawn(move || {
        let mut down = false;
        let mut last_reason = String::new();
        loop {
            if prefs_rx.is_closed() {
                break;
            }
            let conn = match futures_lite::future::block_on(Connection::session()) {
                Ok(conn) => conn,
                Err(e) => {
                    let reason = format!("cannot connect to session D-Bus: {e}");
                    if !down || reason != last_reason {
                        eprintln!("deltatune: MPRIS {reason} (retrying)");
                    }
                    down = true;
                    last_reason = reason;
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            };
            if down {
                eprintln!("deltatune: MPRIS reconnected");
                down = false;
                last_reason.clear();
            }
            let result = futures_lite::future::block_on(worker_main(
                conn,
                prefs.clone(),
                tx.clone(),
                prefs_rx.clone(),
                cmd_rx.clone(),
            ));
            if prefs_rx.is_closed() {
                break;
            }
            let reason = match result {
                Ok(()) => "worker loop ended".to_string(),
                Err(e) => e,
            };
            if !down || reason != last_reason {
                eprintln!("deltatune: MPRIS {reason} (retrying)");
            }
            down = true;
            last_reason = reason;
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    (prefs_tx, cmd_tx)
}

pub fn new_prefs_handle() -> SharedPrefs {
    Arc::new(Mutex::new(PlayerPrefs::default()))
}

fn call_list_names(conn: &zbus::blocking::Connection) -> Result<Vec<String>, String> {
    let reply = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .map_err(|e| e.to_string())?;
    reply.body().deserialize().map_err(|e| e.to_string())
}

pub fn list_players() -> Result<Vec<String>, String> {
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let names = call_list_names(&conn)?;
    Ok(names
        .into_iter()
        .filter(|n| n.starts_with(MPRIS_PREFIX))
        .collect())
}

/// One-shot, blocking query for the best current MPRIS player.
pub fn current_media(prefs: &PlayerPrefs) -> Result<Option<MediaInfo>, String> {
    let conn = zbus::blocking::Connection::session()
        .map_err(|e| format!("cannot connect to session D-Bus: {e}"))?;
    let names = call_list_names(&conn).map_err(|e| format!("cannot list MPRIS players: {e}"))?;
    let mut players = HashMap::new();
    for name in names.into_iter().filter(|n| n.starts_with(MPRIS_PREFIX)) {
        let owner = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetNameOwner",
                &(name.as_str(),),
            )
            .ok()
            .and_then(|r| r.body().deserialize::<String>().ok());
        let Some(owner) = owner else { continue };
        let short = name.strip_prefix(MPRIS_PREFIX).unwrap_or(&name);
        let player_name = short.split('.').next().unwrap_or(short).to_string();
        let mut player = Player {
            unique_owner: owner,
            player: player_name,
            ..Player::default()
        };
        if let Ok(reply) = conn.call_method(
            Some(name.as_str()),
            PLAYER_PATH,
            Some(PROPS_IFACE),
            "GetAll",
            &(PLAYER_IFACE,),
        ) {
            if let Ok(props) = reply.body().deserialize::<HashMap<String, OwnedValue>>() {
                player.apply_properties(&props);
            }
        }
        players.insert(name, player);
    }
    Ok(select_best(&players, prefs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(owner: &str, status: PlaybackStatus, title: &str) -> Player {
        Player {
            unique_owner: owner.into(),
            player: "player".into(),
            status,
            title: title.into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_us: Some(180_000_000),
        }
    }

    #[test]
    fn selects_playing_then_preferred_then_ignored() {
        let mut players = HashMap::new();
        players.insert(
            "org.mpris.MediaPlayer2.spotify".into(),
            player(":1.1", PlaybackStatus::Paused, "Paused"),
        );
        players.insert(
            "org.mpris.MediaPlayer2.firefox".into(),
            player(":1.2", PlaybackStatus::Playing, "Playing"),
        );
        let prefs = PlayerPrefs::default();
        let best = select_best(&players, &prefs).unwrap();
        assert_eq!(best.title, "Playing");

        let ignore = PlayerPrefs {
            ignore: vec!["firefox".into()],
            ..PlayerPrefs::default()
        };
        let best = select_best(&players, &ignore).unwrap();
        assert_eq!(best.title, "Paused");

        let mut players2 = players.clone();
        players2.insert(
            "org.mpris.MediaPlayer2.spotify".into(),
            player(":1.1", PlaybackStatus::Playing, "Spotify"),
        );
        let prefer = PlayerPrefs {
            preferred: vec!["spotify".into()],
            ..PlayerPrefs::default()
        };
        let best = select_best(&players2, &prefer).unwrap();
        assert_eq!(best.title, "Spotify");
    }

    #[test]
    fn ignores_empty_media() {
        let mut players = HashMap::new();
        players.insert(
            "org.mpris.MediaPlayer2.empty".into(),
            Player {
                unique_owner: ":1.3".into(),
                player: "empty".into(),
                status: PlaybackStatus::Playing,
                ..Player::default()
            },
        );
        assert!(select_best(&players, &PlayerPrefs::default()).is_none());
    }
}
