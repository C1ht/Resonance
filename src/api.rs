//! Subsonic / OpenSubsonic API client (Navidrome, Gonic, Airsonic …).
//!
//! Blocking on purpose: every call runs on GPUI's background executor, so a
//! plain `reqwest::blocking` client keeps this simple and runtime-free.

use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CLIENT_NAME: &str = "Resonance";
const API_VERSION: &str = "1.16.1";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtistRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub artists: Vec<ArtistRef>,
    /// OpenSubsonic: the album's artists (for album headers)
    pub album_artists: Vec<ArtistRef>,
    pub display_artist: Option<String>,
    pub track: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub cover_art: Option<String>,
    pub size: Option<u64>,
    pub content_type: Option<String>,
    pub suffix: Option<String>,
    pub duration: Option<u32>,
    pub bit_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub sampling_rate: Option<u32>,
    pub play_count: Option<u32>,
    pub starred: Option<String>,
    pub user_rating: Option<u8>,
    pub replay_gain: Option<ReplayGainInfo>,
    pub channel_count: Option<u32>,
    pub path: Option<String>,
    pub comment: Option<String>,
    pub bpm: Option<u32>,
    pub created: Option<String>,
    pub played: Option<String>,
    pub music_brainz_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ReplayGainInfo {
    pub track_gain: Option<f32>,
    pub album_gain: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_peak: Option<f32>,
}

impl Song {
    pub fn artist_name(&self) -> &str {
        self.display_artist.as_deref().or(self.artist.as_deref()).unwrap_or("Unknown artist")
    }
    pub fn dur(&self) -> f64 {
        self.duration.unwrap_or(0) as f64
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Album {
    pub id: String,
    pub name: String,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    /// OpenSubsonic: every credited artist
    pub artists: Vec<ArtistRef>,
    pub display_artist: Option<String>,
    pub cover_art: Option<String>,
    pub song_count: Option<u32>,
    pub duration: Option<u32>,
    pub play_count: Option<u32>,
    pub played: Option<String>,
    pub starred: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub song: Vec<Song>,
}

impl Album {
    pub fn artist_name(&self) -> &str {
        self.display_artist.as_deref().or(self.artist.as_deref()).unwrap_or("Unknown artist")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub cover_art: Option<String>,
    pub artist_image_url: Option<String>,
    pub album_count: Option<u32>,
    pub starred: Option<String>,
    pub album: Vec<Album>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtistInfo {
    pub biography: Option<String>,
    pub large_image_url: Option<String>,
    pub similar_artist: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub comment: Option<String>,
    pub owner: Option<String>,
    /// Smart playlists can't be edited.
    pub readonly: bool,
    pub song_count: u32,
    pub duration: u32,
    pub cover_art: Option<String>,
    pub entry: Vec<Song>,
}

/// A folder on the server (folder browsing).
#[derive(Debug, Clone, Default)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub cover_art: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Directory {
    pub name: String,
    pub parent: Option<String>,
    pub folders: Vec<Folder>,
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Genre {
    pub value: String,
    pub song_count: u32,
    pub album_count: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchResult {
    pub artist: Vec<Artist>,
    pub album: Vec<Album>,
    pub song: Vec<Song>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RadioStation {
    pub id: String,
    pub name: String,
    pub stream_url: String,
    pub home_page_url: Option<String>,
}

/// Saved credentials for one server. We never store the password: only the
/// salted token Subsonic auth needs (md5(password + salt)).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    pub token: String,
    pub salt: String,
}

// ---------------------------------------------------------------------------
// Auth helpers
// ---------------------------------------------------------------------------

pub fn make_salt() -> String {
    use rand::Rng;
    let bytes: [u8; 8] = rand::thread_rng().r#gen();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn make_token(password: &str, salt: &str) -> String {
    format!("{:x}", md5::compute(format!("{password}{salt}")))
}

pub fn normalize_url(url: &str) -> String {
    let mut u = url.trim().trim_end_matches('/').to_string();
    if !u.is_empty() && !u.starts_with("http://") && !u.starts_with("https://") {
        u = format!("http://{u}");
    }
    u
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Client {
    pub server: Server,
    http: reqwest::blocking::Client,
}

pub type Params<'a> = &'a [(&'a str, String)];

impl Client {
    pub fn new(server: Server) -> Self {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .expect("http client");
        Self { server, http }
    }

    pub fn url(&self, endpoint: &str, params: Params) -> String {
        let s = &self.server;
        let mut q = format!("u={}&t={}&s={}&v={API_VERSION}&c={CLIENT_NAME}&f=json", urlencoding::encode(&s.username), s.token, s.salt);
        for (k, v) in params {
            if v.is_empty() {
                continue;
            }
            q.push('&');
            q.push_str(k);
            q.push('=');
            q.push_str(&urlencoding::encode(v));
        }
        format!("{}/rest/{endpoint}?{q}", s.url)
    }

    /// Calls an endpoint and returns the `subsonic-response` body.
    pub fn call(&self, endpoint: &str, params: Params) -> Result<Value> {
        // long parameter lists (whole playlists) go as a form POST: URLs have length limits
        let req = if params.len() > 60 {
            let url = self.url(endpoint, &[]);
            let form: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
            self.http.post(url).form(&form)
        } else {
            self.http.get(self.url(endpoint, params))
        };
        let res = req.send().map_err(|e| anyhow!("Could not reach the server ({})", e.without_url()))?;
        if !res.status().is_success() {
            bail!("HTTP {}", res.status());
        }
        let mut json: Value = res.json().context("Not a Subsonic server")?;
        let body = json.get_mut("subsonic-response").map(Value::take).ok_or_else(|| anyhow!("Not a Subsonic server"))?;
        if body.get("status").and_then(Value::as_str) != Some("ok") {
            let msg = body.pointer("/error/message").and_then(Value::as_str).unwrap_or("Unknown error");
            bail!("{msg}");
        }
        Ok(body)
    }

    fn get<T: DeserializeOwned + Default>(&self, endpoint: &str, params: Params, pointer: &str) -> Result<T> {
        let body = self.call(endpoint, params)?;
        match body.pointer(pointer) {
            Some(v) => Ok(serde_json::from_value(v.clone()).with_context(|| format!("bad {endpoint} response"))?),
            None => Ok(T::default()),
        }
    }

    // ---- media urls ------------------------------------------------------
    pub fn cover_url(&self, id: &str, size: u32) -> String {
        self.url("getCoverArt", &[("id", id.to_string()), ("size", size.to_string())])
    }
    pub fn stream_url(&self, id: &str) -> String {
        self.url("stream", &[("id", id.to_string())])
    }
    pub fn download_url(&self, id: &str) -> String {
        self.url("download", &[("id", id.to_string())])
    }
    /// Stream with the user's quality settings (`max_bitrate` 0 / format "raw" = original).
    pub fn stream_url_with(&self, id: &str, max_bitrate: u32, format: &str) -> String {
        let mut p = vec![("id", id.to_string())];
        if max_bitrate > 0 {
            p.push(("maxBitRate", max_bitrate.to_string()));
        }
        if !format.is_empty() && format != "raw" {
            p.push(("format", format.to_string()));
            p.push(("estimateContentLength", "true".into()));
        }
        self.url("stream", &p)
    }

    // ---- internet radio ---------------------------------------------------
    pub fn radio_stations(&self) -> Result<Vec<RadioStation>> {
        self.get("getInternetRadioStations", &[], "/internetRadioStations/internetRadioStation")
    }
    pub fn save_radio(&self, id: Option<&str>, name: &str, url: &str, home: &str) -> Result<()> {
        let mut p = vec![("name", name.to_string()), ("streamUrl", url.to_string()), ("homepageUrl", home.to_string())];
        match id {
            Some(id) => {
                p.push(("id", id.to_string()));
                self.call("updateInternetRadioStation", &p).map(|_| ())
            }
            None => self.call("createInternetRadioStation", &p).map(|_| ()),
        }
    }
    pub fn delete_radio(&self, id: &str) -> Result<()> {
        self.call("deleteInternetRadioStation", &[("id", id.into())]).map(|_| ())
    }

    // ---- play queue (resume on another device) ----------------------------
    pub fn play_queue(&self) -> Result<(Vec<Song>, Option<String>, f64)> {
        let body = self.call("getPlayQueue", &[])?;
        let Some(pq) = body.get("playQueue") else { return Ok((vec![], None, 0.)) };
        let songs: Vec<Song> = pq.get("entry").map(|e| serde_json::from_value(e.clone()).unwrap_or_default()).unwrap_or_default();
        let current = pq.get("current").and_then(|c| c.as_str().map(String::from).or_else(|| c.as_i64().map(|n| n.to_string())));
        let pos = pq.get("position").and_then(Value::as_f64).unwrap_or(0.) / 1000.;
        Ok((songs, current, pos))
    }
    pub fn save_play_queue(&self, ids: &[String], current: Option<&str>, position: f64) -> Result<()> {
        let mut p: Vec<(&str, String)> = ids.iter().map(|id| ("id", id.clone())).collect();
        if let Some(c) = current {
            p.push(("current", c.to_string()));
            p.push(("position", ((position * 1000.) as u64).to_string()));
        }
        self.call("savePlayQueue", &p).map(|_| ())
    }

    // ---- library ----------------------------------------------------------
    /// (scanning, song count, last scan time)
    pub fn scan_status(&self) -> Result<(bool, Option<u64>, Option<String>)> {
        let body = self.call("getScanStatus", &[])?;
        let s = body.get("scanStatus").cloned().unwrap_or(Value::Null);
        Ok((
            s.get("scanning").and_then(Value::as_bool).unwrap_or(false),
            s.get("count").and_then(Value::as_u64),
            s.get("lastScan").and_then(Value::as_str).map(String::from),
        ))
    }
    pub fn start_scan(&self) -> Result<()> {
        self.call("startScan", &[]).map(|_| ())
    }

    /// Raw bytes (cover art for palette extraction).
    pub fn bytes(&self, url: &str) -> Result<Vec<u8>> {
        let res = self.http.get(url).send()?;
        if !res.status().is_success() {
            bail!("HTTP {}", res.status());
        }
        Ok(res.bytes()?.to_vec())
    }

    // ---- system ----------------------------------------------------------
    pub fn ping(&self) -> Result<()> {
        self.call("ping", &[]).map(|_| ())
    }

    // ---- folders ---------------------------------------------------------
    /// Top-level folders of every music folder (`getIndexes`), A–Z.
    pub fn folder_roots(&self) -> Result<Vec<Folder>> {
        let body = self.call("getIndexes", &[])?;
        let mut out = Vec::new();
        if let Some(index) = body.pointer("/indexes/index").and_then(Value::as_array) {
            for group in index {
                for a in group.get("artist").and_then(Value::as_array).into_iter().flatten() {
                    out.push(Folder {
                        id: a.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
                        name: a.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                        cover_art: a.get("coverArt").and_then(Value::as_str).map(str::to_string),
                    });
                }
            }
        }
        Ok(out)
    }
    /// One folder's subfolders and songs (`getMusicDirectory`).
    pub fn directory(&self, id: &str) -> Result<Directory> {
        let body = self.call("getMusicDirectory", &[("id", id.into())])?;
        let d = body.get("directory").cloned().unwrap_or_default();
        let mut dir = Directory {
            name: d.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            parent: d.get("parent").and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_string),
            folders: Vec::new(),
            songs: Vec::new(),
        };
        for c in d.get("child").and_then(Value::as_array).into_iter().flatten() {
            if c.get("isDir").and_then(Value::as_bool).unwrap_or(false) {
                dir.folders.push(Folder {
                    id: c.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
                    name: c.get("title").or_else(|| c.get("name")).and_then(Value::as_str).unwrap_or_default().to_string(),
                    cover_art: c.get("coverArt").and_then(Value::as_str).map(str::to_string),
                });
            } else if let Ok(song) = serde_json::from_value::<Song>(c.clone()) {
                dir.songs.push(song);
            }
        }
        Ok(dir)
    }

    // ---- browsing --------------------------------------------------------
    pub fn album_list(&self, kind: &str, size: u32, offset: u32) -> Result<Vec<Album>> {
        self.get("getAlbumList2", &[("type", kind.into()), ("size", size.to_string()), ("offset", offset.to_string())], "/albumList2/album")
    }
    pub fn album(&self, id: &str) -> Result<Album> {
        self.get("getAlbum", &[("id", id.into())], "/album")
    }
    pub fn artists(&self) -> Result<Vec<Artist>> {
        let body = self.call("getArtists", &[])?;
        let mut out = Vec::new();
        if let Some(index) = body.pointer("/artists/index").and_then(Value::as_array) {
            for group in index {
                if let Some(list) = group.get("artist") {
                    out.extend(serde_json::from_value::<Vec<Artist>>(list.clone()).unwrap_or_default());
                }
            }
        }
        Ok(out)
    }
    pub fn artist(&self, id: &str) -> Result<Artist> {
        self.get("getArtist", &[("id", id.into())], "/artist")
    }
    pub fn artist_info(&self, id: &str) -> Result<ArtistInfo> {
        self.get("getArtistInfo2", &[("id", id.into()), ("count", "12".into())], "/artistInfo2")
    }
    pub fn top_songs(&self, artist: &str, count: u32) -> Result<Vec<Song>> {
        self.get("getTopSongs", &[("artist", artist.into()), ("count", count.to_string())], "/topSongs/song")
    }
    /// Album lists with genre / year filters (`byGenre`, `byYear`).
    pub fn album_list_by(&self, kind: &str, size: u32, genre: Option<&str>, years: Option<(i32, i32)>) -> Result<Vec<Album>> {
        let mut p = vec![("type", kind.to_string()), ("size", size.to_string())];
        if let Some(g) = genre {
            p.push(("genre", g.to_string()));
        }
        if let Some((a, b)) = years {
            p.push(("fromYear", a.to_string()));
            p.push(("toYear", b.to_string()));
        }
        self.get("getAlbumList2", &p, "/albumList2/album")
    }
    /// Albums by release year, newest first.
    pub fn album_list_by_year(&self, size: u32, offset: u32) -> Result<Vec<Album>> {
        self.get(
            "getAlbumList2",
            &[
                ("type", "byYear".into()),
                ("fromYear", "3000".into()),
                ("toYear", "0".into()),
                ("size", size.to_string()),
                ("offset", offset.to_string()),
            ],
            "/albumList2/album",
        )
    }
    pub fn album_list_genre(&self, genre: &str, size: u32, offset: u32) -> Result<Vec<Album>> {
        self.get(
            "getAlbumList2",
            &[("type", "byGenre".into()), ("genre", genre.into()), ("size", size.to_string()), ("offset", offset.to_string())],
            "/albumList2/album",
        )
    }
    /// Every song, a page at a time (search3 with an empty query, as Navidrome allows).
    pub fn all_songs(&self, offset: u32, count: u32) -> Result<Vec<Song>> {
        self.get(
            "search3",
            &[
                ("query", "\"\"".into()),
                ("artistCount", "0".into()),
                ("albumCount", "0".into()),
                ("songCount", count.to_string()),
                ("songOffset", offset.to_string()),
            ],
            "/searchResult3/song",
        )
    }
    pub fn song(&self, id: &str) -> Result<Song> {
        self.get("getSong", &[("id", id.into())], "/song")
    }
    pub fn similar_songs(&self, id: &str, count: u32) -> Result<Vec<Song>> {
        self.get("getSimilarSongs2", &[("id", id.into()), ("count", count.to_string())], "/similarSongs2/song")
    }
    pub fn random_songs_by(&self, size: u32, genre: Option<&str>, years: Option<(i32, i32)>) -> Result<Vec<Song>> {
        let mut p = vec![("size", size.to_string())];
        if let Some(g) = genre {
            p.push(("genre", g.to_string()));
        }
        if let Some((a, b)) = years {
            p.push(("fromYear", a.to_string()));
            p.push(("toYear", b.to_string()));
        }
        self.get("getRandomSongs", &p, "/randomSongs/song")
    }
    pub fn random_songs(&self, size: u32) -> Result<Vec<Song>> {
        self.get("getRandomSongs", &[("size", size.to_string())], "/randomSongs/song")
    }
    pub fn genres(&self) -> Result<Vec<Genre>> {
        self.get("getGenres", &[], "/genres/genre")
    }
    /// search3 with how many artists / albums / songs to return (a filtered search wants more of one kind).
    pub fn search_counts(&self, query: &str, artists: u32, albums: u32, songs: u32) -> Result<SearchResult> {
        self.get(
            "search3",
            &[("query", query.into()), ("artistCount", artists.to_string()), ("albumCount", albums.to_string()), ("songCount", songs.to_string())],
            "/searchResult3",
        )
    }
    pub fn starred(&self) -> Result<SearchResult> {
        self.get("getStarred2", &[], "/starred2")
    }
    pub fn star(&self, id: &str, on: bool) -> Result<()> {
        self.call(if on { "star" } else { "unstar" }, &[("id", id.into())]).map(|_| ())
    }
    pub fn set_rating(&self, id: &str, rating: u8) -> Result<()> {
        self.call("setRating", &[("id", id.into()), ("rating", rating.to_string())]).map(|_| ())
    }
    /// Songs similar to an artist (for artist radio).
    pub fn artist_radio(&self, artist_id: &str, count: u32) -> Result<Vec<Song>> {
        self.get("getSimilarSongs", &[("id", artist_id.into()), ("count", count.to_string())], "/similarSongs/song")
    }
    pub fn scrobble(&self, id: &str, submission: bool) -> Result<()> {
        self.call("scrobble", &[("id", id.into()), ("submission", submission.to_string())]).map(|_| ())
    }

    // ---- playlists -------------------------------------------------------
    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        self.get("getPlaylists", &[], "/playlists/playlist")
    }
    pub fn playlist(&self, id: &str) -> Result<Playlist> {
        self.get("getPlaylist", &[("id", id.into())], "/playlist")
    }
    pub fn create_playlist(&self, name: &str, song_ids: &[String]) -> Result<Playlist> {
        let mut p = vec![("name", name.to_string())];
        p.extend(song_ids.iter().map(|id| ("songId", id.clone())));
        self.get("createPlaylist", &p, "/playlist")
    }
    pub fn rename_playlist(&self, id: &str, name: &str) -> Result<()> {
        self.call("updatePlaylist", &[("playlistId", id.into()), ("name", name.into())]).map(|_| ())
    }
    pub fn add_to_playlist(&self, id: &str, song_ids: &[String]) -> Result<()> {
        let mut p = vec![("playlistId", id.to_string())];
        p.extend(song_ids.iter().map(|s| ("songIdToAdd", s.clone())));
        self.call("updatePlaylist", &p).map(|_| ())
    }
    pub fn remove_from_playlist(&self, id: &str, indexes: &[usize]) -> Result<()> {
        let mut p = vec![("playlistId", id.to_string())];
        p.extend(indexes.iter().map(|i| ("songIndexToRemove", i.to_string())));
        self.call("updatePlaylist", &p).map(|_| ())
    }
    /// Replaces a playlist's songs (used for reordering).
    pub fn set_playlist_songs(&self, id: &str, song_ids: &[String]) -> Result<()> {
        let mut p = vec![("playlistId", id.to_string())];
        p.extend(song_ids.iter().map(|s| ("songId", s.clone())));
        self.call("createPlaylist", &p).map(|_| ())
    }
    pub fn delete_playlist(&self, id: &str) -> Result<()> {
        self.call("deletePlaylist", &[("id", id.into())]).map(|_| ())
    }
    pub fn search_songs(&self, query: &str, count: u32) -> Result<Vec<Song>> {
        self.get(
            "search3",
            &[("query", query.into()), ("artistCount", "0".into()), ("albumCount", "0".into()), ("songCount", count.to_string())],
            "/searchResult3/song",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> Client {
        Client::new(Server {
            id: "t".into(),
            name: "mock".into(),
            url: "http://localhost:4533".into(),
            username: "admin".into(),
            token: "t".into(),
            salt: "s".into(),
        })
    }

    #[test]
    fn stream_urls_carry_quality_settings() {
        let c = client();
        assert!(!c.stream_url_with("x", 0, "raw").contains("maxBitRate"));
        let u = c.stream_url_with("x", 192, "opus");
        assert!(u.contains("maxBitRate=192") && u.contains("format=opus") && u.contains("estimateContentLength=true"));
    }

    /// Against the mock server (see playlist_roundtrip).
    #[test]
    #[ignore]
    fn rating_roundtrip() {
        let c = client();
        let id = c.random_songs(1).unwrap()[0].id.clone();
        c.set_rating(&id, 4).unwrap();
        assert_eq!(c.song(&id).unwrap().user_rating, Some(4));
        c.set_rating(&id, 0).unwrap();
        assert_ne!(c.song(&id).unwrap().user_rating, Some(4));
    }

    /// Against the mock server (see playlist_roundtrip).
    #[test]
    #[ignore]
    fn play_queue_and_scan() {
        let c = client();
        let ids: Vec<String> = c.random_songs(3).unwrap().into_iter().map(|s| s.id).collect();
        c.save_play_queue(&ids, Some(&ids[1]), 42.5).unwrap();
        let (songs, current, pos) = c.play_queue().unwrap();
        assert_eq!(songs.len(), 3);
        assert_eq!(current.as_deref(), Some(ids[1].as_str()));
        assert!((pos - 42.5).abs() < 0.01);
        let (_, count, _) = c.scan_status().unwrap();
        assert!(count.unwrap_or(0) > 0);
    }

    /// Against the mock server: `node ../resonance/scripts/mock-server.mjs`, then
    /// `cargo test -- --ignored playlist_roundtrip`.
    #[test]
    #[ignore]
    fn playlist_roundtrip() {
        let c = Client::new(Server {
            id: "t".into(),
            name: "mock".into(),
            url: "http://localhost:4533".into(),
            username: "admin".into(),
            token: "t".into(),
            salt: "s".into(),
        });
        let songs: Vec<String> = c.random_songs(4).unwrap().into_iter().map(|s| s.id).collect();
        let p = c.create_playlist("Roundtrip", &songs[..2]).unwrap();
        assert_eq!(c.playlist(&p.id).unwrap().entry.len(), 2);
        c.add_to_playlist(&p.id, &songs[2..]).unwrap();
        assert_eq!(c.playlist(&p.id).unwrap().entry.len(), 4);
        c.remove_from_playlist(&p.id, &[0]).unwrap();
        let after: Vec<String> = c.playlist(&p.id).unwrap().entry.into_iter().map(|s| s.id).collect();
        assert_eq!(after, songs[1..].to_vec());
        let reversed: Vec<String> = after.iter().rev().cloned().collect();
        c.set_playlist_songs(&p.id, &reversed).unwrap();
        assert_eq!(c.playlist(&p.id).unwrap().entry.into_iter().map(|s| s.id).collect::<Vec<_>>(), reversed);
        c.rename_playlist(&p.id, "Renamed").unwrap();
        assert_eq!(c.playlist(&p.id).unwrap().name, "Renamed");
        c.delete_playlist(&p.id).unwrap();
        assert!(c.playlists().unwrap().iter().all(|x| x.id != p.id));
    }
}
