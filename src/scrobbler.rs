//! Direct scrobbling to Last.fm or any Last.fm-API-compatible service
//! (Libre.fm, Maloja, Koito…), independent of the Subsonic server's own
//! scrobbling. Listens are queued on disk and sent in batches, so plays made
//! offline (or while the service is down) arrive later. Blocking: call from
//! background threads.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::Song;
use crate::config::{self, ScrobblerConfig, Settings};

pub const LASTFM: &str = "https://ws.audioscrobbler.com/2.0/";
pub const LIBREFM: &str = "https://libre.fm/2.0/";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    artist: String,
    track: String,
    album: Option<String>,
    duration: Option<u32>,
    /// unix seconds when playback started
    timestamp: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrobbleQueue {
    queue: Vec<Pending>,
    pub last_error: Option<String>,
}

static HTTP: LazyLock<reqwest::blocking::Client> =
    LazyLock::new(|| reqwest::blocking::Client::builder().timeout(Duration::from_secs(15)).user_agent("Resonance").build().expect("http client"));
static FLUSHING: Mutex<()> = Mutex::new(());

/// api_sig: md5 of the params sorted by name (name+value pairs) plus the secret.
fn sign(params: &BTreeMap<String, String>, secret: &str) -> String {
    let base: String = params.iter().filter(|(k, _)| *k != "format" && *k != "callback").map(|(k, v)| format!("{k}{v}")).collect();
    format!("{:x}", md5::compute(format!("{base}{secret}")))
}

fn call(cfg: &ScrobblerConfig, method: &str, params: BTreeMap<String, String>) -> Result<Value> {
    let mut all = params;
    all.insert("method".into(), method.into());
    all.insert("api_key".into(), cfg.api_key.clone());
    let sig = sign(&all, &cfg.api_secret);
    all.insert("api_sig".into(), sig);
    all.insert("format".into(), "json".into());
    let host = reqwest::Url::parse(&cfg.endpoint).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| cfg.endpoint.clone());
    let res = HTTP.post(&cfg.endpoint).form(&all).send().map_err(|e| anyhow!("Couldn't reach {host}: {}", e.without_url()))?;
    let status = res.status();
    let json: Value = res.json().unwrap_or(Value::Null); // some servers answer errors in XML
    if let Some(code) = json.get("error").and_then(Value::as_i64) {
        let msg = json.get("message").and_then(Value::as_str).unwrap_or("error");
        bail!(ScrobbleError { code, message: msg.to_string() });
    }
    if !status.is_success() {
        bail!(ScrobbleError { code: status.as_u16() as i64, message: format!("HTTP {status}") });
    }
    Ok(json)
}

#[derive(Debug)]
pub struct ScrobbleError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for ScrobbleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ScrobbleError {}

/// Signs in (auth.getMobileSession). Returns (session key, username); the password isn't kept.
pub fn connect(cfg: &ScrobblerConfig, username: &str, password: &str) -> Result<(String, String)> {
    let mut p = BTreeMap::new();
    p.insert("username".to_string(), username.to_string());
    p.insert("password".to_string(), password.to_string());
    let json = call(cfg, "auth.getMobileSession", p)?;
    let key = json.pointer("/session/key").and_then(Value::as_str).ok_or_else(|| anyhow!("The server didn't return a session"))?;
    let name = json.pointer("/session/name").and_then(Value::as_str).unwrap_or(username);
    Ok((key.to_string(), name.to_string()))
}

fn active() -> Option<ScrobblerConfig> {
    let c = config::load::<Settings>("settings.json").scrobbler;
    (c.enabled && !c.session_key.is_empty() && !c.api_key.is_empty() && !c.endpoint.is_empty()).then_some(c)
}

fn artist_of(s: &Song) -> String {
    s.artists.first().map(|a| a.name.clone()).or_else(|| s.artist.clone()).unwrap_or_default()
}

pub fn now_playing(song: &Song) {
    let Some(cfg) = active() else { return };
    let artist = artist_of(song);
    if artist.is_empty() || song.title.is_empty() {
        return;
    }
    let mut p = BTreeMap::new();
    p.insert("artist".into(), artist);
    p.insert("track".into(), song.title.clone());
    p.insert("sk".into(), cfg.session_key.clone());
    if let Some(a) = &song.album {
        p.insert("album".into(), a.clone());
    }
    if let Some(d) = song.duration {
        p.insert("duration".into(), d.to_string());
    }
    if let Err(e) = call(&cfg, "track.updateNowPlaying", p) {
        handle_error(&e);
    }
}

/// Queues a finished listen (Last.fm rules are applied by the caller) and sends the queue.
pub fn listen(song: &Song, started_at: u64) {
    if active().is_none() || song.duration.is_some_and(|d| d <= 30) {
        return;
    }
    let artist = artist_of(song);
    if artist.is_empty() || song.title.is_empty() {
        return;
    }
    let mut q: ScrobbleQueue = config::load("scrobbles.json");
    q.queue.push(Pending { artist, track: song.title.clone(), album: song.album.clone(), duration: song.duration, timestamp: started_at });
    let excess = q.queue.len().saturating_sub(2000);
    q.queue.drain(..excess);
    config::save("scrobbles.json", &q);
    flush();
}

/// Sends queued listens, 50 at a time. Safe to call often.
pub fn flush() {
    let Some(cfg) = active() else { return };
    let Ok(_guard) = FLUSHING.try_lock() else { return };
    loop {
        let mut q: ScrobbleQueue = config::load("scrobbles.json");
        if q.queue.is_empty() {
            break;
        }
        let batch: Vec<Pending> = q.queue.iter().take(50).cloned().collect();
        let mut p = BTreeMap::new();
        p.insert("sk".into(), cfg.session_key.clone());
        for (i, b) in batch.iter().enumerate() {
            p.insert(format!("artist[{i}]"), b.artist.clone());
            p.insert(format!("track[{i}]"), b.track.clone());
            p.insert(format!("timestamp[{i}]"), b.timestamp.to_string());
            if let Some(a) = &b.album {
                p.insert(format!("album[{i}]"), a.clone());
            }
            if let Some(d) = b.duration {
                p.insert(format!("duration[{i}]"), d.to_string());
            }
        }
        match call(&cfg, "track.scrobble", p) {
            Ok(_) => {
                q.queue.drain(..batch.len());
                q.last_error = None;
                config::save("scrobbles.json", &q);
            }
            Err(e) => {
                handle_error(&e);
                break;
            }
        }
    }
}

fn handle_error(e: &anyhow::Error) {
    // 9: invalid session key: the user has to sign in again
    if e.downcast_ref::<ScrobbleError>().is_some_and(|s| s.code == 9) {
        config::update_settings(|s| s.scrobbler.session_key.clear());
    }
    let mut q: ScrobbleQueue = config::load("scrobbles.json");
    q.last_error = Some(e.to_string());
    config::save("scrobbles.json", &q);
    eprintln!("[scrobbler] {e}");
}

/// (pending count, last error) for the settings page.
pub fn status() -> (usize, Option<String>) {
    let q: ScrobbleQueue = config::load("scrobbles.json");
    (q.queue.len(), q.last_error)
}

#[cfg(test)]
mod tests {
    #[test]
    fn signature_matches_lastfm_rules() {
        let mut p = std::collections::BTreeMap::new();
        p.insert("method".to_string(), "auth.getMobileSession".to_string());
        p.insert("api_key".to_string(), "k".to_string());
        p.insert("format".to_string(), "json".to_string());
        // format is excluded; keys are sorted
        let expected = format!("{:x}", md5::compute("api_keykmethodauth.getMobileSessionsecret"));
        assert_eq!(super::sign(&p, "secret"), expected);
    }
}
