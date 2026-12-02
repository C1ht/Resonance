//! Small JSON files under ~/.config/resonance-rust: session (servers, never
//! passwords), settings, and the play queue.

use std::path::PathBuf;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::api::{Server, Song};

/// Full path of a config file.
pub fn path(name: &str) -> PathBuf {
    dir().join(name)
}

fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("resonance-rust")
}

/// Load-modify-save for settings.json.
pub fn update_settings(f: impl FnOnce(&mut Settings)) -> Settings {
    let mut s: Settings = load("settings.json");
    f(&mut s);
    save("settings.json", &s);
    s
}

pub fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    std::fs::read_to_string(dir().join(name)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Writes atomically (temp file + rename) so a crash never leaves half a file.
pub fn save<T: Serialize>(name: &str, value: &T) {
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    let Ok(json) = serde_json::to_string(value) else { return };
    let tmp = d.join(format!(".{name}.tmp"));
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(tmp, d.join(name));
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub servers: Vec<Server>,
    pub active: Option<String>,
}

impl Session {
    pub fn active_server(&self) -> Option<&Server> {
        let id = self.active.as_ref()?;
        self.servers.iter().find(|s| &s.id == id)
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    Dark,
    Light,
    /// Follow the desktop's light/dark setting (the portal's color-scheme).
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReplayGain {
    #[default]
    Off,
    Track,
    Album,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WordSync {
    /// Exact word timing when the file has it, otherwise estimated.
    #[default]
    Auto,
    /// Only exact word timing.
    Exact,
    Off,
}

/// A Last.fm-API-compatible scrobbler the app talks to directly (Last.fm,
/// Libre.fm, Maloja, Koito…). The password is never stored, only the session key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScrobblerConfig {
    pub enabled: bool,
    /// "lastfm" | "librefm" | "custom"
    pub service: String,
    pub endpoint: String,
    pub api_key: String,
    pub api_secret: String,
    pub session_key: String,
    pub username: String,
}

impl Default for ScrobblerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            service: "lastfm".into(),
            endpoint: "https://ws.audioscrobbler.com/2.0/".into(),
            api_key: String::new(),
            api_secret: String::new(),
            session_key: String::new(),
            username: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemePref,
    pub volume: f32,
    pub queue_open: bool,
    /// Look lyrics up on LRCLIB when the server has none.
    pub online_lyrics: bool,
    /// AudioMuse-AI (sonic similarity + text search); empty url = off.
    pub audiomuse: AudioMuseConfig,
    /// kbps, 0 = original.
    pub max_bitrate: u32,
    /// Transcode format ("raw" = original / let the server decide).
    pub format: String,
    pub gapless: bool,
    pub replay_gain: ReplayGain,
    /// dB added on top of ReplayGain.
    pub replay_gain_preamp: f32,
    pub word_sync: WordSync,
    /// Report plays to the Subsonic server (play counts, and its own Last.fm/ListenBrainz).
    pub scrobble: bool,
    pub scrobbler: ScrobblerConfig,
    /// Save the queue on the server so another device can resume it.
    pub sync_queue: bool,
    /// cpal device id; empty = system default.
    pub output_device: String,
    pub speed: f64,
    /// Sidebar shrunk to an icon rail (Ctrl+B).
    pub sidebar_collapsed: bool,
    /// Seconds songs overlap at the change; 0 = off (gapless).
    pub crossfade: f32,
    pub eq_enabled: bool,
    /// dB per band (see `audio::eq::BANDS`).
    pub eq_gains: [f32; 10],
    /// Desktop notification when the song changes (only while the window is in the background).
    pub notifications: bool,
    /// Tray icon; while it's on, closing the window keeps the music playing.
    pub tray: bool,
    /// Discord "Listening to" status, through the user's own Discord application id.
    pub discord: bool,
    pub discord_app_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AudioMuseConfig {
    pub url: String,
    pub token: String,
    /// Which media server AudioMuse should scope results to (multi-server setups).
    pub server: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemePref::System,
            volume: 0.8,
            queue_open: false,
            online_lyrics: true,
            audiomuse: AudioMuseConfig::default(),
            max_bitrate: 0,
            format: "raw".into(),
            gapless: true,
            replay_gain: ReplayGain::Off,
            replay_gain_preamp: 0.,
            word_sync: WordSync::Auto,
            scrobble: true,
            scrobbler: ScrobblerConfig::default(),
            sync_queue: true,
            output_device: String::new(),
            speed: 1.,
            sidebar_collapsed: false,
            crossfade: 0.,
            eq_enabled: false,
            eq_gains: [0.; 10],
            notifications: true,
            tray: false,
            discord: false,
            discord_app_id: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedQueue {
    pub server: String,
    pub songs: Vec<Song>,
    pub index: usize,
    pub position: f64,
}
