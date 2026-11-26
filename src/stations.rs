//! Stations: endless, self-refilling queues. Unlike mixes (a fixed list built
//! once a day) a station picks its next songs as you listen, a few at a time:
//! songs you let play become seeds for the next picks, skipped songs stop
//! being seeds.
//!
//! Songs come from AudioMuse-AI when configured (sonic similarity, plus CLAP
//! text search for the vibe stations), otherwise from the server's similar
//! songs and your genres.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use gpui::App;

use crate::api::{Album, Client, Song};
use crate::audiomuse;
use crate::player::PlayerEvent;
use crate::recommend::{favourite_artists, listening_seeds, par_map, shuffled, similar_songs};
use crate::state;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Glyph {
    User,
    Compass,
    Heart,
    Moon,
    Bolt,
    Leaf,
    Sun,
    Focus,
    Rain,
    Genre,
}

impl Glyph {
    pub fn icon(self) -> &'static str {
        match self {
            Glyph::User => "user",
            Glyph::Compass => "compass",
            Glyph::Heart => "heart",
            Glyph::Moon => "moon",
            Glyph::Bolt => "bolt",
            Glyph::Leaf => "leaf",
            Glyph::Sun => "sun",
            Glyph::Focus => "focus",
            Glyph::Rain => "rain",
            Glyph::Genre => "music",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub glyph: Glyph,
    /// Gradient stops for the artwork, 0xRRGGBB.
    pub tones: (u32, u32),
}

struct Vibe {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    glyph: Glyph,
    tones: (u32, u32),
    /// description for AudioMuse's CLAP text search
    query: &'static str,
    /// genre keywords for the fallback without CLAP
    genres: &'static [&'static str],
}

const PERSONAL: [(&str, &str, &str, Glyph, (u32, u32)); 3] = [
    ("st-you", "Your Station", "Songs you love and more like them", Glyph::User, (0xff6a3d, 0xc2185b)),
    ("st-discovery", "Discovery Station", "Things you haven't heard, picked for you", Glyph::Compass, (0x2f80ed, 0x6a3de8)),
    ("st-favourites", "Favourites Station", "Your starred songs and their neighbours", Glyph::Heart, (0xe8456b, 0x8e2de2)),
];

const VIBES: [Vibe; 6] = [
    Vibe {
        id: "st-vibe-chill",
        title: "Chill",
        subtitle: "Mellow and easy",
        glyph: Glyph::Leaf,
        tones: (0x33b3a6, 0x2d6a8f),
        query: "calm relaxing chill mellow laid-back music",
        genres: &["ambient", "chill", "lo-fi", "lofi", "downtempo", "acoustic", "trip-hop", "trip hop", "dream pop", "bossa", "lounge"],
    },
    Vibe {
        id: "st-vibe-energy",
        title: "Energy",
        subtitle: "Upbeat and loud",
        glyph: Glyph::Bolt,
        tones: (0xff9f1c, 0xe63946),
        query: "energetic upbeat high energy driving powerful music",
        genres: &["rock", "punk", "dance", "edm", "electro", "house", "metal", "drum", "techno", "hip-hop", "hip hop", "rap", "garage"],
    },
    Vibe {
        id: "st-vibe-focus",
        title: "Focus",
        subtitle: "Instrumental, few words",
        glyph: Glyph::Focus,
        tones: (0x5c6bc0, 0x26418f),
        query: "instrumental ambient music for concentration without vocals",
        genres: &[
            "ambient",
            "classical",
            "instrumental",
            "post-rock",
            "post rock",
            "piano",
            "soundtrack",
            "score",
            "minimal",
            "modern classical",
            "neoclassical",
        ],
    },
    Vibe {
        id: "st-vibe-feelgood",
        title: "Feel Good",
        subtitle: "Bright and cheerful",
        glyph: Glyph::Sun,
        tones: (0xffc93c, 0xff6f61),
        query: "happy cheerful feel-good sunny uplifting music",
        genres: &["pop", "funk", "soul", "disco", "reggae", "motown", "indie pop", "ska", "afrobeat"],
    },
    Vibe {
        id: "st-vibe-night",
        title: "Late Night",
        subtitle: "Smooth and moody",
        glyph: Glyph::Moon,
        tones: (0x3a1c71, 0x0f2027),
        query: "late night smooth moody nocturnal atmospheric music",
        genres: &["jazz", "r&b", "rnb", "soul", "trip-hop", "trip hop", "downtempo", "neo-soul", "synthwave", "chillwave"],
    },
    Vibe {
        id: "st-vibe-melancholy",
        title: "Melancholy",
        subtitle: "Slow and wistful",
        glyph: Glyph::Rain,
        tones: (0x6b7a8f, 0x2c3e50),
        query: "sad melancholic emotional slow wistful music",
        genres: &["folk", "singer-songwriter", "slowcore", "sadcore", "blues", "americana", "indie folk", "shoegaze"],
    },
];

const GENRE_TONES: [(u32, u32); 4] = [(0x11998e, 0x38ef7d), (0xc94b4b, 0x4b134f), (0xf7971e, 0xb06ab3), (0x4568dc, 0xb06ab3)];

// ---------------------------------------------------------------------------
// What's available
// ---------------------------------------------------------------------------

static CLAP: LazyLock<Mutex<Option<(String, bool)>>> = LazyLock::new(Default::default);

/// Whether AudioMuse's CLAP text search answers (checked once per configuration).
fn clap_available() -> bool {
    if !audiomuse::enabled() {
        return false;
    }
    let c = audiomuse::cfg();
    let key = format!("{}|{}|{}", c.url, c.token, c.server);
    if let Some((k, ok)) = CLAP.lock().unwrap().clone()
        && k == key
    {
        return ok;
    }
    let ok = audiomuse::text_search("music", 1).map(|r| !r.is_empty()).unwrap_or(false);
    *CLAP.lock().unwrap() = Some((key, ok));
    ok
}

fn match_genres(keywords: &[&str], all: &[String]) -> Vec<String> {
    all.iter()
        .filter(|g| {
            let l = g.to_lowercase();
            keywords.iter().any(|k| l == *k || l.contains(k))
        })
        .cloned()
        .collect()
}

/// All stations for this library, personal ones first.
pub fn list(c: &Client) -> Vec<Station> {
    let (genres, clap, frequent) = std::thread::scope(|s| {
        let g = s.spawn(|| c.genres().unwrap_or_default());
        let cl = s.spawn(clap_available);
        let f = s.spawn(|| c.album_list("frequent", 40, 0).unwrap_or_default());
        (g.join().unwrap_or_default(), cl.join().unwrap_or(false), f.join().unwrap_or_default())
    });
    let names: Vec<String> = genres.iter().filter(|g| g.song_count > 0).map(|g| g.value.clone()).collect();
    let mut out: Vec<Station> = PERSONAL
        .iter()
        .map(|(id, t, s, g, tones)| Station { id: id.to_string(), title: t.to_string(), subtitle: s.to_string(), glyph: *g, tones: *tones })
        .collect();
    for v in &VIBES {
        if clap || !match_genres(v.genres, &names).is_empty() {
            out.push(Station { id: v.id.into(), title: v.title.into(), subtitle: v.subtitle.into(), glyph: v.glyph, tones: v.tones });
        }
    }
    // genre stations for the genres you actually play
    let mut played: std::collections::HashMap<String, f64> = Default::default();
    for a in &frequent {
        if let Some(g) = &a.genre {
            *played.entry(g.clone()).or_default() += (2. + a.play_count.unwrap_or(0) as f64).log2();
        }
    }
    let mut top: Vec<_> = genres.into_iter().filter(|g| g.song_count >= 15).collect();
    top.sort_by(|a, b| played.get(&b.value).unwrap_or(&0.).total_cmp(played.get(&a.value).unwrap_or(&0.)).then(b.song_count.cmp(&a.song_count)));
    for (i, g) in top.into_iter().take(4).enumerate() {
        out.push(Station {
            id: format!("st-genre-{}", g.value),
            title: format!("{} Station", g.value),
            subtitle: format!("{} you know and new finds", g.value),
            glyph: Glyph::Genre,
            tones: GENRE_TONES[i % GENRE_TONES.len()],
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Session state: what's been queued, what you let play, what you skipped
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Session {
    id: String,
    queued: HashSet<String>,
    liked: Vec<Song>,
    skipped: HashSet<String>,
    last_artists: Vec<String>,
    batch: usize,
    familiar: Option<Vec<Song>>,
    seeds: Option<Vec<Song>>,
    clap_ids: Option<Vec<String>>,
    genres: Option<Vec<String>>,
    fav_artists: Option<HashSet<String>>,
}

static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(Default::default);

const BATCH: usize = 8;

fn pick<T: Clone>(v: &[T], n: usize) -> Vec<T> {
    shuffled(v).into_iter().take(n).collect()
}

/// Takes up to `n` songs not queued yet, avoiding the same artist twice in a row.
fn take(s: &Session, list: &[Song], n: usize, out: &mut Vec<Song>) {
    let mut added = 0;
    for song in list {
        if added >= n {
            break;
        }
        if s.queued.contains(&song.id) || out.iter().any(|o| o.id == song.id) {
            continue;
        }
        let recent: Vec<&str> = s.last_artists.iter().map(String::as_str).chain(out.iter().filter_map(|o| o.artist.as_deref())).collect();
        let recent = &recent[recent.len().saturating_sub(3)..];
        if song.artist.as_deref().is_some_and(|a| recent.contains(&a)) {
            continue;
        }
        out.push(song.clone());
        added += 1;
    }
}

/// Base seeds plus whatever you've let play this session.
fn seeds_for(s: &mut Session, base: impl FnOnce() -> Vec<Song>, n: usize) -> Vec<Song> {
    let pool = s.seeds.get_or_insert_with(base).clone();
    let liked: Vec<Song> = s.liked.iter().filter(|x| !s.skipped.contains(&x.id)).rev().take(6).cloned().collect();
    // as the session goes on, lean more on what you've been listening to here
    let from_liked = if s.batch == 0 { 0 } else { liked.len().min(n.div_ceil(2)) };
    let mut out = pick(&liked, from_liked);
    out.extend(pick(&pool, n - from_liked));
    out
}

fn neighbours(c: &Client, seeds: &[Song], per: u32) -> Vec<Song> {
    crate::recommend::interleave(&par_map(seeds, |x| similar_songs(c, x, per)))
}

fn familiar_pool(c: &Client) -> Vec<Song> {
    let frequent: Vec<Album> = c.album_list("frequent", 12, 0).unwrap_or_default();
    let mut songs: Vec<Song> = par_map(&frequent, |a| c.album(&a.id).map(|x| x.song).unwrap_or_default())
        .into_iter()
        .flatten()
        .filter(|s| s.play_count.unwrap_or(0) > 0)
        .collect();
    songs.sort_by(|a, b| b.play_count.cmp(&a.play_count));
    songs.truncate(80);
    songs
}

fn genre_batch(c: &Client, s: &Session, genres: &[String], out: &mut Vec<Song>) {
    if genres.is_empty() {
        return;
    }
    let lower: HashSet<String> = genres.iter().map(|g| g.to_lowercase()).collect();
    let in_genre = |x: &Song| x.genre.as_ref().is_none_or(|g| lower.contains(&g.to_lowercase()));
    let random: Vec<Song> = par_map(&pick(genres, 3), |g| c.random_songs_by(20, Some(g), None).unwrap_or_default()).into_iter().flatten().collect();
    // songs you've played before go first, so the station feels like yours
    let mut ranked = shuffled(&random);
    ranked.sort_by_key(|x| x.play_count.unwrap_or(0) == 0);
    let liked: Vec<Song> = s.liked.iter().filter(|x| !s.skipped.contains(&x.id) && in_genre(x)).rev().take(4).cloned().collect();
    let seeds = if liked.is_empty() {
        pick(&ranked.iter().filter(|x| x.play_count.unwrap_or(0) > 0).cloned().collect::<Vec<_>>(), 2)
    } else {
        pick(&liked, 2)
    };
    let near: Vec<Song> = neighbours(c, &seeds, 25).into_iter().filter(|x| in_genre(x)).collect();
    take(s, &ranked, 4, out);
    take(s, &near, BATCH.saturating_sub(out.len()), out);
    take(s, &ranked, BATCH.saturating_sub(out.len()), out);
}

/// The next few songs for a station. Blocking.
pub fn next_batch(c: &Client, id: &str) -> Vec<Song> {
    let mut s = SESSION.lock().unwrap();
    if s.id != id {
        *s = Session { id: id.into(), ..Default::default() };
    }
    let mut out = Vec::new();
    match id {
        "st-you" => {
            // roughly 1 in 3 is a song you already play a lot, the rest are neighbours
            let familiar = s.familiar.get_or_insert_with(|| familiar_pool(c)).clone();
            let seeds = seeds_for(&mut s, || listening_seeds(c, 16), 3);
            let near = neighbours(c, &seeds, 25);
            take(&s, &pick(&familiar[..familiar.len().min(40)], 10), 3, &mut out);
            take(&s, &near, BATCH - out.len(), &mut out);
        }
        "st-discovery" => {
            let favs = s.fav_artists.get_or_insert_with(|| favourite_artists(c, 10).into_iter().map(|a| a.id).collect()).clone();
            let seeds = seeds_for(&mut s, || listening_seeds(c, 16), 4);
            let near = neighbours(c, &seeds, 40);
            let unplayed: Vec<Song> = near.iter().filter(|x| x.play_count.unwrap_or(0) == 0).cloned().collect();
            // prefer artists you don't already play a lot
            let mut ordered: Vec<Song> = unplayed.iter().filter(|x| x.artist_id.as_ref().is_none_or(|a| !favs.contains(a))).cloned().collect();
            ordered.extend(unplayed);
            take(&s, &ordered, BATCH, &mut out);
            if out.len() < BATCH / 2 {
                let few: Vec<Song> = near.into_iter().filter(|x| x.play_count.unwrap_or(0) < 3).collect();
                take(&s, &few, BATCH - out.len(), &mut out);
            }
        }
        "st-favourites" => {
            let starred = s.familiar.get_or_insert_with(|| c.starred().map(|r| r.song).unwrap_or_default()).clone();
            let base = starred.clone();
            let seeds = seeds_for(&mut s, || if base.is_empty() { listening_seeds(c, 12) } else { base }, 3);
            let near = neighbours(c, &seeds, 25);
            if !starred.is_empty() {
                take(&s, &pick(&starred, 12), 4, &mut out);
            }
            take(&s, &near, BATCH - out.len(), &mut out);
        }
        v if v.starts_with("st-vibe-") => {
            let vibe = VIBES.iter().find(|x| x.id == v).expect("known vibe");
            if clap_available() {
                // CLAP: songs whose sound matches the vibe, widening the window as the
                // session goes on, plus neighbours of songs you let play that also fit
                let ids = s
                    .clap_ids
                    .get_or_insert_with(|| {
                        audiomuse::text_search(vibe.query, 300).map(|r| r.into_iter().map(|t| t.item_id).collect()).unwrap_or_default()
                    })
                    .clone();
                let fits: HashSet<&String> = ids.iter().collect();
                let liked: Vec<Song> = s.liked.iter().filter(|x| !s.skipped.contains(&x.id) && fits.contains(&x.id)).rev().take(4).cloned().collect();
                if !liked.is_empty() {
                    let near: Vec<Song> = neighbours(c, &pick(&liked, 2), 30).into_iter().filter(|x| fits.contains(&x.id)).collect();
                    take(&s, &near, 3, &mut out);
                }
                let window: Vec<String> = ids[..ids.len().min(60 + s.batch * 30)].iter().filter(|x| !s.queued.contains(*x)).cloned().collect();
                let songs = audiomuse::resolve_songs(c, &pick(&window, 24));
                take(&s, &songs, BATCH - out.len(), &mut out);
            } else {
                let genres = s
                    .genres
                    .get_or_insert_with(|| {
                        let all: Vec<String> = c.genres().unwrap_or_default().into_iter().filter(|g| g.song_count > 0).map(|g| g.value).collect();
                        match_genres(vibe.genres, &all)
                    })
                    .clone();
                genre_batch(c, &s, &genres, &mut out);
            }
        }
        g if g.starts_with("st-genre-") => {
            let genre = g.trim_start_matches("st-genre-").to_string();
            genre_batch(c, &s, &[genre], &mut out);
        }
        _ => {}
    }
    // never come back empty-handed while the library has something to play
    if out.len() < 3 {
        take(&s, &c.random_songs(30).unwrap_or_default(), BATCH - out.len(), &mut out);
    }
    s.batch += 1;
    for x in &out {
        s.queued.insert(x.id.clone());
    }
    let mut artists = std::mem::take(&mut s.last_artists);
    artists.extend(out.iter().map(|x| x.artist.clone().unwrap_or_default()));
    s.last_artists = artists[artists.len().saturating_sub(3)..].to_vec();
    out
}

// ---------------------------------------------------------------------------
// Playing
// ---------------------------------------------------------------------------

static STARTING: Mutex<Option<String>> = Mutex::new(None);
static FILLING: Mutex<bool> = Mutex::new(false);

pub fn starting() -> Option<String> {
    STARTING.lock().unwrap().clone()
}

/// Starts a station straight away; it keeps itself topped up from here.
pub fn play(station: Station, cx: &mut App) {
    if STARTING.lock().unwrap().is_some() {
        return;
    }
    *STARTING.lock().unwrap() = Some(station.id.clone());
    *SESSION.lock().unwrap() = Session::default(); // a fresh start
    cx.refresh_windows();
    let id = station.id.clone();
    state::spawn_app_any(
        cx,
        move |c| next_batch(c, &id),
        move |songs: Vec<Song>, cx| {
            *STARTING.lock().unwrap() = None;
            if songs.is_empty() {
                eprintln!("[stations] nothing to play for {}", station.title);
                return cx.refresh_windows();
            }
            let player = state::player(cx);
            player.update(cx, |p, cx| {
                p.play_songs(songs, 0, Some(station.title.clone()), false, cx);
                p.station = Some(station.id.clone());
            });
            top_up(cx, true);
            cx.refresh_windows();
        },
    );
}

/// Adds a batch when the station is close to running out.
fn top_up(cx: &mut App, force: bool) {
    let player = state::player(cx);
    let (id, ahead) = {
        let p = player.read(cx);
        let Some(id) = p.station.clone() else { return };
        (id, p.queue.len().saturating_sub(p.index.map(|i| i + 1).unwrap_or(0)))
    };
    if (!force && ahead >= 4) || *FILLING.lock().unwrap() {
        return;
    }
    *FILLING.lock().unwrap() = true;
    let id2 = id.clone();
    state::spawn_app_any(
        cx,
        move |c| next_batch(c, &id2),
        move |more: Vec<Song>, cx| {
            *FILLING.lock().unwrap() = false;
            let player = state::player(cx);
            player.update(cx, |p, cx| {
                if p.station.as_deref() == Some(id.as_str()) {
                    p.extend_queue(more, cx);
                }
            });
        },
    );
}

/// Watches playback: learns from what you let play versus skip, and tops the
/// station up as it nears the end of what's queued.
pub fn watch(cx: &mut App) {
    let player = state::player(cx);
    cx.subscribe(&player, |player, ev: &PlayerEvent, cx| {
        if !matches!(ev, PlayerEvent::Track) {
            return;
        }
        let (station, last) = {
            let p = player.read(cx);
            (p.station.clone(), p.last_played.clone())
        };
        let Some(id) = station else { return };
        if let Some((song, listened, dur)) = last {
            let mut s = SESSION.lock().unwrap();
            if s.id == id {
                if listened >= (45f64).min((if dur > 0. { dur } else { 180. }) * 0.5) {
                    s.liked.push(song);
                } else if listened < 30. {
                    s.skipped.insert(song.id);
                }
            }
        }
        top_up(cx, false);
    })
    .detach();
}
