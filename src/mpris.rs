use crate::display::{media_filter_passes, MediaInfo, PlaybackStatus};
use futures_lite::StreamExt;
use futures_util::future::{select, Either};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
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

#[derive(Clone, Debug, Default)]
struct Player {
    unique_owner: String,
    player: String,
    status: PlaybackStatus,
    title: String,
    artist: String,
    album: String,
}

impl Player {
    fn media(&self) -> MediaInfo {
        MediaInfo {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            player: self.player.clone(),
            status: self.status,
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
            }
        }
    }
}

struct Worker {
    conn: Connection,
    players: HashMap<String, Player>,
    prefs: SharedPrefs,
    tx: calloop::channel::Sender<Option<MediaInfo>>,
    last_sent: Option<Option<MediaInfo>>,
}

impl Worker {
    async fn attach_player(&mut self, name: &str, unique_owner: String) {
        let short = name.strip_prefix(MPRIS_PREFIX).unwrap_or(name);
        let player_name = short.split('.').next().unwrap_or(short).to_string();
        let mut player = Player { unique_owner, player: player_name, ..Player::default() };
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
        let mut best: Option<(&str, &Player, i32)> = None;
        for (name, player) in &self.players {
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
        let current = best.map(|(_, p, _)| p.media());
        if self.last_sent.as_ref() != Some(&current) {
            self.last_sent = Some(current.clone());
            let _ = self.tx.send(current);
        }
    }
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

async fn worker_main(
    conn: Connection,
    prefs: SharedPrefs,
    tx: calloop::channel::Sender<Option<MediaInfo>>,
    prefs_rx: async_channel::Receiver<()>,
) {
    let mut worker = Worker {
        conn: conn.clone(),
        players: HashMap::new(),
        prefs,
        tx,
        last_sent: None,
    };

    let names_rule = match build_names_rule() {
        Ok(rule) => rule,
        Err(e) => {
            eprintln!("deltatune: failed to build NameOwnerChanged rule: {e}");
            return;
        }
    };
    let props_rule = match build_props_rule() {
        Ok(rule) => rule,
        Err(e) => {
            eprintln!("deltatune: failed to build PropertiesChanged rule: {e}");
            return;
        }
    };

    let mut name_stream = match MessageStream::for_match_rule(names_rule, &conn, Some(64)).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("deltatune: failed to watch MPRIS name owners: {e}");
            return;
        }
    };
    let mut props_stream = match MessageStream::for_match_rule(props_rule, &conn, Some(256)).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("deltatune: failed to watch MPRIS properties: {e}");
            return;
        }
    };

    if let Ok(reply) = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .await
    {
        if let Ok(names) = reply.body().deserialize::<Vec<String>>() {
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
        }
    }
    worker.evaluate();

    loop {
        let mut names_next = Box::pin(name_stream.next());
        let mut props_next = Box::pin(props_stream.next());
        let mut prefs_next = Box::pin(prefs_rx.recv());
        let event = select(
            select(names_next.as_mut(), props_next.as_mut()),
            prefs_next.as_mut(),
        )
        .await;
        match event {
            Either::Left((Either::Left((Some(Ok(msg)), _)), _)) => {
                if let Err(e) = handle_name_signal(&mut worker, &msg).await {
                    eprintln!("deltatune: MPRIS name signal error: {e}");
                }
            }
            Either::Left((Either::Left((Some(Err(e)), _)), _)) => {
                eprintln!("deltatune: NameOwnerChanged stream error: {e}");
            }
            Either::Left((Either::Right((Some(Ok(msg)), _)), _)) => {
                if let Err(e) = handle_props_signal(&mut worker, &msg) {
                    eprintln!("deltatune: MPRIS properties signal error: {e}");
                }
            }
            Either::Left((Either::Right((Some(Err(e)), _)), _)) => {
                eprintln!("deltatune: PropertiesChanged stream error: {e}");
            }
            Either::Right((Ok(()), _)) => {}
            _ => break,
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

fn handle_props_signal(worker: &mut Worker, msg: &Message) -> zbus::Result<()> {
    let sender = msg.header().sender().map(|s| s.to_string()).unwrap_or_default();
    let (_iface, changed, _invalidated): (String, HashMap<String, OwnedValue>, Vec<String>) =
        msg.body().deserialize()?;
    for player in worker.players.values_mut() {
        if player.unique_owner == sender {
            player.apply_properties(&changed);
        }
    }
    Ok(())
}

pub fn spawn(
    prefs: SharedPrefs,
    tx: calloop::channel::Sender<Option<MediaInfo>>,
) -> async_channel::Sender<()> {
    let (prefs_tx, prefs_rx) = async_channel::unbounded::<()>();
    let builder = std::thread::Builder::new().name("mpris".into());
    let _ = builder.spawn(move || {
        futures_lite::future::block_on(async move {
            match Connection::session().await {
                Ok(conn) => worker_main(conn, prefs, tx, prefs_rx).await,
                Err(e) => {
                    eprintln!("deltatune: cannot connect to session D-Bus: {e}");
                }
            }
        });
    });
    prefs_tx
}

pub fn new_prefs_handle() -> SharedPrefs {
    Arc::new(Mutex::new(PlayerPrefs::default()))
}

pub fn list_players() -> Result<Vec<String>, String> {
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let reply = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .map_err(|e| e.to_string())?;
    let names: Vec<String> = reply.body().deserialize().map_err(|e| e.to_string())?;
    Ok(names.into_iter().filter(|n| n.starts_with(MPRIS_PREFIX)).collect())
}
