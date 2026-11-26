//! AudioMuse-AI client (https://github.com/NeptuneHub/AudioMuse-AI).
//! AudioMuse analyses the library's audio and answers "what sounds like this"
//! and "what sounds like <description>" (CLAP text search). Its track ids are
//! the media server's song ids, so results map straight back onto songs.
//! Blocking: call from the background executor.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::api::{Client, Song};
use crate::config::{self, AudioMuseConfig, Settings};

#[derive(Debug, Clone, Deserialize)]
pub struct AmTrack {
    pub item_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AmArtist {
    #[serde(default)]
    pub artist_id: Option<String>,
}

pub fn cfg() -> AudioMuseConfig {
    config::load::<Settings>("settings.json").audiomuse
}

pub fn enabled() -> bool {
    !cfg().url.trim().is_empty()
}

static HTTP: LazyLock<reqwest::blocking::Client> =
    LazyLock::new(|| reqwest::blocking::Client::builder().timeout(Duration::from_secs(20)).build().expect("http client"));

fn request(path: &str, params: &[(&str, String)], body: Option<Value>) -> Result<Value> {
    let c = cfg();
    let base = c.url.trim().trim_end_matches('/');
    if base.is_empty() {
        bail!("AudioMuse-AI isn't configured");
    }
    let mut q: Vec<(String, String)> = params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    if !c.server.trim().is_empty() {
        q.push(("server".into(), c.server.trim().into()));
    }
    let url = format!("{base}{path}");
    let mut req = match &body {
        Some(b) => HTTP.post(&url).json(b),
        None => HTTP.get(&url),
    }
    .query(&q);
    if !c.token.trim().is_empty() {
        req = req.bearer_auth(c.token.trim());
    }
    let res = req.send().map_err(|e| anyhow!("Couldn't reach AudioMuse-AI: {}", e.without_url()))?;
    match res.status().as_u16() {
        401 | 403 => bail!("AudioMuse-AI rejected the API token"),
        s if !(200..300).contains(&s) => bail!("AudioMuse-AI returned HTTP {s}"),
        _ => {}
    }
    Ok(res.json()?)
}

fn tracks(v: Value) -> Vec<AmTrack> {
    let arr = match v {
        Value::Array(a) => a,
        Value::Object(mut o) => o.remove("results").and_then(|r| r.as_array().cloned()).unwrap_or_default(),
        _ => vec![],
    };
    arr.into_iter().filter_map(|x| serde_json::from_value::<AmTrack>(x).ok()).filter(|t| !t.item_id.is_empty()).collect()
}

/// Songs that sound like `song_id` (excluding the seed itself).
pub fn similar_tracks(song_id: &str, n: u32) -> Result<Vec<AmTrack>> {
    let v = request("/api/similar_tracks", &[("item_id", song_id.into()), ("n", n.to_string()), ("eliminate_duplicates", "true".into())], None)?;
    Ok(tracks(v).into_iter().filter(|t| t.item_id != song_id).collect())
}

/// Artists that sound like this one (some versions key artists by name).
pub fn similar_artists(id: &str, name: &str, n: u32) -> Result<Vec<AmArtist>> {
    let parse = |v: Value| serde_json::from_value::<Vec<AmArtist>>(v).map_err(anyhow::Error::from);
    request("/api/similar_artists", &[("artist", id.into()), ("n", n.to_string())], None)
        .and_then(parse)
        .or_else(|_| request("/api/similar_artists", &[("artist", name.into()), ("n", n.to_string())], None).and_then(parse))
}

/// Songs whose sound matches a description ("calm acoustic evening").
/// Fails when CLAP is disabled or the library hasn't been analysed for it.
pub fn text_search(query: &str, limit: u32) -> Result<Vec<AmTrack>> {
    let server = cfg().server.trim().to_string();
    let mut body = serde_json::json!({ "query": query, "limit": limit });
    if !server.is_empty() {
        body["server"] = Value::String(server);
    }
    Ok(tracks(request("/api/clap/search", &[], Some(body))?))
}

/// Checks the URL/token by asking for neighbours of a real song.
pub fn test(c: &Client) -> Result<String> {
    let seed = c.random_songs(1)?.into_iter().next().ok_or_else(|| anyhow!("Your library is empty"))?;
    let res = similar_tracks(&seed.id, 5)?;
    let clap = text_search("music", 1).map(|r| !r.is_empty()).unwrap_or(false);
    Ok(if res.is_empty() {
        format!("Connected, but AudioMuse-AI has no matches for “{}” yet. Has the library been analysed?", seed.title)
    } else {
        format!(
            "Connected: found {} songs similar to “{}”.{}",
            res.len(),
            seed.title,
            if clap { " Text search is available too." } else { " Text search (CLAP) is off, so vibe stations use your genres." }
        )
    })
}

// ---------------------------------------------------------------------------
// Resolving ids into full songs (cover art, duration, format)
// ---------------------------------------------------------------------------

static SONGS: LazyLock<Mutex<HashMap<String, Option<Song>>>> = LazyLock::new(Default::default);

/// Full songs for ids, in order, fetched 8 at a time and cached.
pub fn resolve_songs(c: &Client, ids: &[String]) -> Vec<Song> {
    let missing: Vec<String> = {
        let cache = SONGS.lock().unwrap();
        ids.iter().filter(|id| !cache.contains_key(*id)).cloned().collect()
    };
    if !missing.is_empty() {
        let chunks: Vec<Vec<String>> = missing.chunks(missing.len().div_ceil(8)).map(|c| c.to_vec()).collect();
        let fetched: Vec<(String, Option<Song>)> = std::thread::scope(|s| {
            let handles: Vec<_> =
                chunks.iter().map(|chunk| s.spawn(move || chunk.iter().map(|id| (id.clone(), c.song(id).ok())).collect::<Vec<_>>())).collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        SONGS.lock().unwrap().extend(fetched);
    }
    let cache = SONGS.lock().unwrap();
    ids.iter().filter_map(|id| cache.get(id).cloned().flatten()).collect()
}
