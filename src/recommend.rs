//! Recommendations: AudioMuse-AI when configured (sonic similarity of your own
//! files), otherwise the server's similar-songs / similar-artists data.
//! Everything here is blocking; run it on the background executor.

use std::collections::{HashMap, HashSet};

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

use crate::api::{Album, Artist, Client, Song};
use crate::audiomuse;
use crate::config;

pub fn shuffled<T: Clone>(v: &[T]) -> Vec<T> {
    let mut v = v.to_vec();
    v.shuffle(&mut rand::thread_rng());
    v
}

pub fn uniq(songs: Vec<Song>) -> Vec<Song> {
    let mut seen = HashSet::new();
    songs.into_iter().filter(|s| seen.insert(s.id.clone())).collect()
}

/// Interleaves lists so each seed's neighbours alternate instead of clumping.
pub fn interleave<T: Clone>(lists: &[Vec<T>]) -> Vec<T> {
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..longest {
        for l in lists {
            if let Some(x) = l.get(i) {
                out.push(x.clone());
            }
        }
    }
    out
}

/// Runs `f` for each item on its own thread (the calls are network-bound).
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    std::thread::scope(|s| {
        let handles: Vec<_> = items.iter().map(|x| s.spawn(|| f(x))).collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

/// Songs that go well after `seed`.
pub fn similar_songs(c: &Client, seed: &Song, n: u32) -> Vec<Song> {
    if audiomuse::enabled() {
        match audiomuse::similar_tracks(&seed.id, n) {
            Ok(hits) if !hits.is_empty() => {
                let ids: Vec<String> = hits.into_iter().map(|h| h.item_id).collect();
                let songs = audiomuse::resolve_songs(c, &ids);
                if !songs.is_empty() {
                    return songs;
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("[recommend] AudioMuse-AI failed, using the server instead: {e}"),
        }
    }
    let server = c.similar_songs(&seed.id, n).unwrap_or_default();
    if !server.is_empty() {
        return server.into_iter().filter(|s| s.id != seed.id).collect();
    }
    // last resort: same genre
    c.random_songs_by(n, seed.genre.as_deref(), None).unwrap_or_default().into_iter().filter(|s| s.id != seed.id).collect()
}

/// Similar artists that are actually in the library.
pub fn similar_artists(c: &Client, id: &str, name: &str, n: usize) -> Vec<Artist> {
    if audiomuse::enabled() {
        if let Ok(hits) = audiomuse::similar_artists(id, name, n as u32) {
            let ids: Vec<String> = hits.into_iter().filter_map(|h| h.artist_id).filter(|a| a != id).collect();
            let list: Vec<Artist> = par_map(&ids, |a| c.artist(a).ok()).into_iter().flatten().collect();
            if !list.is_empty() {
                return list;
            }
        }
    }
    // Navidrome only gives ids for similar artists that exist in the library
    c.artist_info(id).map(|i| i.similar_artist).unwrap_or_default().into_iter().filter(|a| !a.id.is_empty() && a.id != id).take(n).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtistRef {
    pub id: String,
    pub name: String,
}

/// The artists you play most, weighted by play counts of frequent and recent albums.
pub fn favourite_artists(c: &Client, limit: usize) -> Vec<ArtistRef> {
    let (frequent, recent) = std::thread::scope(|s| {
        let f = s.spawn(|| c.album_list("frequent", 40, 0).unwrap_or_default());
        let r = s.spawn(|| c.album_list("recent", 30, 0).unwrap_or_default());
        (f.join().unwrap_or_default(), r.join().unwrap_or_default())
    });
    let mut score: HashMap<String, (String, f64)> = HashMap::new();
    let mut add = |a: &Album, w: f64| {
        if let (Some(id), Some(name)) = (&a.artist_id, &a.artist) {
            score.entry(id.clone()).or_insert((name.clone(), 0.)).1 += w;
        }
    };
    for a in &frequent {
        add(a, (2. + a.play_count.unwrap_or(0) as f64).log2());
    }
    let n = recent.len().max(1) as f64;
    for (i, a) in recent.iter().enumerate() {
        add(a, 2. - i as f64 / n); // recent listening counts for a lot
    }
    let mut list: Vec<_> = score.into_iter().collect();
    list.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    list.into_iter().take(limit).map(|(id, (name, _))| ArtistRef { id, name }).collect()
}

/// Songs that represent what you usually listen to: top tracks of your most
/// played artists plus some favourites.
pub fn listening_seeds(c: &Client, count: usize) -> Vec<Song> {
    let artists = favourite_artists(c, 5);
    let tops = par_map(&artists, |a| shuffled(&c.top_songs(&a.name, 4).unwrap_or_default()));
    let fav = shuffled(&c.starred().map(|s| s.song).unwrap_or_default()).into_iter().take(4).collect::<Vec<_>>();
    let mut lists = tops;
    lists.push(fav);
    let seeds = uniq(interleave(&lists));
    if seeds.is_empty() {
        return c.random_songs(count as u32).unwrap_or_default(); // brand-new library / no history
    }
    seeds.into_iter().take(count).collect()
}

pub fn covers(songs: &[Song]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for s in songs {
        let (Some(cover), Some(key)) = (&s.cover_art, s.album_id.as_ref().or(s.cover_art.as_ref())) else { continue };
        if seen.insert(key.clone()) {
            out.push(cover.clone());
        }
        if out.len() == 4 {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Daily mixes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Mix {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub covers: Vec<String>,
    pub songs: Vec<Song>,
    /// Special mixes (On Repeat, Discovery…) get a tinted band, `0xRRGGBB`.
    pub tone: Option<u32>,
    pub special: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MixCache {
    key: String,
    mixes: Vec<Mix>,
}

fn today() -> String {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0);
    days.to_string()
}

pub fn day_seed() -> u64 {
    today().parse().unwrap_or(0)
}

fn mix_key(c: &Client) -> String {
    format!("v2|{}|{}", c.server.id, today())
}

/// Today's mixes for this server (cached on disk for the day).
pub fn mixes(c: &Client, force: bool) -> Vec<Mix> {
    let cache: MixCache = config::load("mixes.json");
    if !force && cache.key == mix_key(c) && !cache.mixes.is_empty() {
        return cache.mixes;
    }
    let artists = favourite_artists(c, 6);
    let (daily, special) = std::thread::scope(|s| {
        let d = s.spawn(|| par_map(&artists[..artists.len().min(4)], |a| build_mix(c, a)));
        let sp = s.spawn(|| special_mixes(c, &artists));
        (d.join().unwrap_or_default(), sp.join().unwrap_or_default())
    });
    let mut out: Vec<Mix> = daily.into_iter().flatten().collect();
    for (i, m) in out.iter_mut().enumerate() {
        m.id = format!("mix-{}", i + 1);
        m.title = format!("Mix {}", i + 1);
    }
    out.extend(special);
    config::save("mixes.json", &MixCache { key: mix_key(c), mixes: out.clone() });
    out
}

/// A cached mix by id (for the mix page).
pub fn cached_mix(id: &str) -> Option<Mix> {
    config::load::<MixCache>("mixes.json").mixes.into_iter().find(|m| m.id == id)
}

fn build_mix(c: &Client, artist: &ArtistRef) -> Option<Mix> {
    let mut seeds = c.top_songs(&artist.name, 6).unwrap_or_default();
    if seeds.len() < 2
        && let Some(album) = c.artist(&artist.id).ok().and_then(|a| a.album.into_iter().next())
    {
        seeds = c.album(&album.id).map(|a| a.song.into_iter().take(6).collect()).unwrap_or(seeds);
    }
    if seeds.is_empty() {
        return None;
    }
    let picked: Vec<Song> = shuffled(&seeds).into_iter().take(3).collect();
    let mut lists = vec![picked.clone()];
    lists.extend(par_map(&picked, |s| similar_songs(c, s, 14)));
    let songs: Vec<Song> = uniq(interleave(&lists)).into_iter().take(30).collect();
    if songs.len() < 6 {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    for s in &songs {
        if let Some(a) = &s.artist
            && !names.contains(a)
        {
            names.push(a.clone());
        }
    }
    let others: Vec<String> = names.iter().filter(|n| **n != artist.name).take(2).cloned().collect();
    let more = names.len() > others.len() + 1;
    let mut subtitle = std::iter::once(artist.name.clone()).chain(others).collect::<Vec<_>>().join(", ");
    if more {
        subtitle.push_str(" and more");
    }
    Some(Mix { id: String::new(), title: String::new(), subtitle, covers: covers(&songs), songs, tone: None, special: false })
}

/// On Repeat, Discovery, Deep Cuts and Favourites Mix.
fn special_mixes(c: &Client, artists: &[ArtistRef]) -> Vec<Mix> {
    let make = |id: &str, title: &str, subtitle: String, tone: u32, songs: Vec<Song>| {
        (songs.len() >= 6).then(|| Mix {
            id: id.into(),
            title: title.into(),
            subtitle,
            covers: covers(&songs),
            songs,
            tone: Some(tone),
            special: true,
        })
    };
    let names = |songs: &[Song]| {
        let mut out: Vec<String> = Vec::new();
        for s in songs {
            if let Some(a) = &s.artist
                && !out.contains(a)
            {
                out.push(a.clone());
            }
        }
        out.into_iter().take(3).collect::<Vec<_>>().join(", ")
    };

    // songs of the albums you play most, with per-song play counts
    let frequent = c.album_list("frequent", 12, 0).unwrap_or_default();
    let album_songs: Vec<Song> = par_map(&frequent, |a| c.album(&a.id).map(|x| x.song).unwrap_or_default()).into_iter().flatten().collect();
    let mut on_repeat: Vec<Song> = album_songs.iter().filter(|s| s.play_count.unwrap_or(0) > 0).cloned().collect();
    on_repeat.sort_by(|a, b| b.play_count.cmp(&a.play_count));
    on_repeat.truncate(40);

    // discovery: neighbours of songs you love that you've never played
    let seeds: Vec<Song> = shuffled(&on_repeat[..on_repeat.len().min(20)]).into_iter().take(5).collect();
    let fav: HashSet<&str> = artists.iter().map(|a| a.id.as_str()).collect();
    let neighbours = uniq(interleave(&par_map(&seeds, |s| similar_songs(c, s, 30))));
    let unplayed: Vec<&Song> = neighbours.iter().filter(|s| s.play_count.unwrap_or(0) == 0).collect();
    let is_fav = |s: &Song| s.artist_id.as_deref().is_some_and(|a| fav.contains(a));
    let discovery: Vec<Song> =
        unplayed.iter().filter(|s| !is_fav(s)).chain(unplayed.iter().filter(|s| is_fav(s))).map(|s| (*s).clone()).take(40).collect();

    // deep cuts: unplayed tracks from your favourite artists' albums
    let artist_albums: Vec<Album> = par_map(&artists[..artists.len().min(4)], |a| {
        c.artist(&a.id).map(|x| shuffled(&x.album).into_iter().take(3).collect::<Vec<Album>>()).unwrap_or_default()
    })
    .into_iter()
    .flatten()
    .collect::<Vec<Album>>();
    let known: HashSet<String> = album_songs.iter().filter_map(|s| s.album_id.clone()).collect();
    let fresh: Vec<Album> = artist_albums.into_iter().filter(|a| !known.contains(&a.id)).collect();
    let extra: Vec<Song> = par_map(&fresh, |a| c.album(&a.id).map(|x| x.song).unwrap_or_default()).into_iter().flatten().collect();
    let pool: Vec<Song> = uniq(album_songs.iter().cloned().chain(extra).filter(|s| s.play_count.unwrap_or(0) == 0 && is_fav(s)).collect());
    let deep: Vec<Song> = shuffled(&pool).into_iter().take(40).collect();

    let starred: Vec<Song> = shuffled(&c.starred().map(|s| s.song).unwrap_or_default()).into_iter().take(60).collect();

    [
        make("mix-repeat", "On Repeat", format!("Songs you can't stop playing · {}", names(&on_repeat)), 0xe0603f, on_repeat),
        make("mix-discovery", "Discovery", format!("New to you, picked from what you play · {}", names(&discovery)), 0x3f7de0, discovery),
        make("mix-deep", "Deep Cuts", format!("Album tracks you've missed by {}", names(&deep)), 0x8a4fd8, deep),
        make("mix-favs", "Favourites Mix", format!("Your liked songs, shuffled · {}", names(&starred)), 0xd8457a, starred),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// ---------------------------------------------------------------------------
// Playlist suggestions
// ---------------------------------------------------------------------------

/// Songs to add to a playlist: neighbours of several of its songs, ranked so
/// tracks close to many of them (close to the playlist as a whole) come
/// first. Never suggests songs already in it; `avoid` (recently shown) only
/// gets used when nothing fresher is left.
pub fn suggest_from(c: &Client, pool: &[Song], exclude: &HashSet<String>, n: usize, seed_count: usize, avoid: &HashSet<String>) -> Vec<Song> {
    use rand::Rng;
    if pool.is_empty() {
        return vec![];
    }
    let seeds: Vec<Song> = shuffled(pool).into_iter().take(seed_count).collect();
    let mut score: HashMap<String, (f64, Option<Song>)> = HashMap::new();
    let mut bump = |id: String, w: f64, song: Option<Song>| {
        if exclude.contains(&id) {
            return;
        }
        let e = score.entry(id).or_insert((0., None));
        e.0 += w;
        if song.is_some() {
            e.1 = song;
        }
    };
    let mut used_am = false;
    if audiomuse::enabled() {
        let results = par_map(&seeds, |s| audiomuse::similar_tracks(&s.id, 40).unwrap_or_default());
        for hits in &results {
            let len = hits.len().max(1) as f64;
            for (rank, h) in hits.iter().enumerate() {
                bump(h.item_id.clone(), 1. - rank as f64 / len + 0.5, None);
                used_am = true;
            }
        }
    }
    if !used_am {
        for list in par_map(&seeds, |s| c.similar_songs(&s.id, 40).unwrap_or_default()) {
            let len = list.len().max(1) as f64;
            for (rank, s) in list.into_iter().enumerate() {
                bump(s.id.clone(), 1. - rank as f64 / len + 0.5, Some(s));
            }
        }
    }
    // a little jitter so equally good picks rotate; recently shown songs go to the back
    let mut rng = rand::thread_rng();
    let mut ranked: Vec<(String, f64, Option<Song>)> = score
        .into_iter()
        .map(|(id, (sc, song))| {
            let r = sc * rng.gen_range(0.8..1.2) - if avoid.contains(&id) { 1000. } else { 0. };
            (id, r, song)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked.truncate(n * 2);
    let missing: Vec<String> = ranked.iter().filter(|r| r.2.is_none()).map(|r| r.0.clone()).collect();
    let resolved: HashMap<String, Song> = audiomuse::resolve_songs(c, &missing).into_iter().map(|s| (s.id.clone(), s)).collect();
    ranked.into_iter().filter_map(|(id, _, s)| s.or_else(|| resolved.get(&id).cloned())).filter(|s| !exclude.contains(&s.id)).take(n).collect()
}

/// Suggestions for a playlist with songs.
pub fn playlist_suggestions(c: &Client, songs: &[Song], n: usize, avoid: &HashSet<String>) -> Vec<Song> {
    let exclude: HashSet<String> = songs.iter().map(|s| s.id.clone()).collect();
    suggest_from(c, songs, &exclude, n, 5, avoid)
}

/// Suggestions for an empty playlist, from your listening history.
pub fn history_suggestions(c: &Client, n: usize, avoid: &HashSet<String>) -> Vec<Song> {
    let seeds = listening_seeds(c, 12);
    let mut out = suggest_from(c, &seeds, &HashSet::new(), n, 6, avoid);
    // history seeds themselves are fair game when the neighbours run dry
    for s in seeds {
        if out.len() >= n {
            break;
        }
        if !out.iter().any(|o| o.id == s.id) {
            out.push(s);
        }
    }
    out
}
