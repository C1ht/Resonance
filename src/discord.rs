//! Discord "Listening to" status, over Discord's local IPC socket (nothing
//! goes over the network from here). Shows title, artist and a progress bar
//! while playing; cleared when paused or turned off. Needs an Application ID
//! from discord.com/developers (its name is what Discord shows after
//! "Listening to"). Covers aren't sent: the server's cover links carry the
//! login token. `RESONANCE_NO_DISCORD=1` keeps test runs out of it.

use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use discord_rich_presence::activity::{Activity, ActivityType, StatusDisplayType, Timestamps};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use gpui::{App, Global};

use crate::state;

#[derive(Clone, PartialEq)]
struct Presence {
    title: String,
    artist: String,
    album: String,
    /// unix ms when the song (would have) started, and when it ends
    start: i64,
    end: i64,
}

enum Msg {
    /// application id, or None to disconnect
    App(Option<String>),
    Set(Option<Presence>),
}

struct DiscordState {
    tx: Sender<Msg>,
    on: bool,
    last: Option<Presence>,
}

impl Global for DiscordState {}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The worker thread owns the IPC connection; it connects lazily and
/// retries on the next update if Discord wasn't running.
fn worker() -> Sender<Msg> {
    let (tx, rx) = channel::<Msg>();
    std::thread::Builder::new()
        .name("discord".into())
        .spawn(move || {
            let mut app: Option<String> = None;
            let mut client: Option<DiscordIpcClient> = None;
            let mut want: Option<Presence> = None;
            loop {
                // wake every 15 s to retry a failed connection
                let msg = rx.recv_timeout(Duration::from_secs(15));
                match msg {
                    Ok(Msg::App(id)) => {
                        if let Some(mut c) = client.take() {
                            let _ = c.clear_activity();
                            let _ = c.close();
                        }
                        app = id.filter(|s| !s.trim().is_empty());
                    }
                    Ok(Msg::Set(p)) => want = p,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if client.is_some() || want.is_none() {
                            continue;
                        }
                    }
                    Err(_) => break,
                }
                let Some(id) = &app else { continue };
                if client.is_none() {
                    let mut c = DiscordIpcClient::new(id.trim());
                    if c.connect().is_err() {
                        continue; // Discord not running: try again later
                    }
                    client = Some(c);
                }
                let Some(c) = client.as_mut() else { continue };
                let res = match &want {
                    Some(p) => {
                        let mut a = Activity::new()
                            .activity_type(ActivityType::Listening)
                            .status_display_type(StatusDisplayType::State)
                            .details(p.title.as_str())
                            .timestamps(Timestamps::new().start(p.start).end(p.end));
                        if !p.artist.is_empty() {
                            a = a.state(p.artist.as_str());
                        }
                        if !p.album.is_empty() {
                            a = a.assets(discord_rich_presence::activity::Assets::new().large_text(p.album.as_str()));
                        }
                        c.set_activity(a)
                    }
                    None => c.clear_activity(),
                };
                if res.is_err() {
                    let _ = c.close();
                    client = None; // reconnect next time
                }
            }
        })
        .expect("discord thread");
    tx
}

/// Watches the player and keeps the status current.
pub fn init(cx: &mut App) {
    let s: crate::config::Settings = crate::config::load("settings.json");
    cx.set_global(DiscordState { tx: worker(), on: false, last: None });
    set(s.discord, s.discord_app_id, cx);
    let player = state::player(cx);
    cx.observe(&player, |player, cx| {
        if !cx.global::<DiscordState>().on {
            return;
        }
        let p = player.read(cx);
        let want = match (p.playing, p.current(), &p.radio) {
            (true, Some(s), None) => {
                let start = now_ms() - (p.live_position() * 1000.) as i64;
                Some(Presence {
                    title: s.title.clone(),
                    artist: s.artist.clone().unwrap_or_default(),
                    album: s.album.clone().unwrap_or_default(),
                    start,
                    end: start + (p.duration * 1000.) as i64,
                })
            }
            _ => None,
        };
        let st = cx.global_mut::<DiscordState>();
        // the player ticks 10×/s: only send real changes (another song, play/pause, a seek)
        let same = match (&st.last, &want) {
            (Some(a), Some(b)) => a.title == b.title && a.artist == b.artist && (a.start - b.start).abs() < 2000,
            (None, None) => true,
            _ => false,
        };
        if !same {
            st.last = want.clone();
            let _ = st.tx.send(Msg::Set(want));
        }
    })
    .detach();
}

/// Turns the status on or off (Settings).
pub fn set(on: bool, app_id: String, cx: &mut App) {
    let on = on && !app_id.trim().is_empty() && std::env::var_os("RESONANCE_NO_DISCORD").is_none();
    let st = cx.global_mut::<DiscordState>();
    st.on = on;
    st.last = None;
    let _ = st.tx.send(Msg::App(on.then_some(app_id)));
    if on {
        // push the current song right away
        state::player(cx).update(cx, |_, cx| cx.notify());
    }
}
