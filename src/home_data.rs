//! Data for the Home page's personalised sections, built from the server
//! (play counts, recents, stars, genres, years, similar songs) plus
//! AudioMuse-AI through `recommend::similar_songs` when configured.
//! Blocking: run on the background executor.

use std::collections::{HashMap, HashSet};

use crate::api::{Album, Artist, ArtistInfo, Client, Song};
use crate::recommend::{self, ArtistRef, day_seed, favourite_artists, interleave, par_map, shuffled, similar_songs};

/// Songs to start with right now: neighbours of what you've been playing.
pub fn quick_picks(c: &Client, current: Option<Song>, n: usize) -> Vec<Song> {
    let recent = c.album_list("recent", 4, 0).unwrap_or_default();
    let recent_songs: Vec<Song> = par_map(&recent[..recent.len().min(3)], |a| c.album(&a.id).ok().and_then(|x| shuffled(&x.song).into_iter().next()))
        .into_iter()
        .flatten()
        .collect();
    let seeds: Vec<Song> = recommend::uniq(current.into_iter().chain(recent_songs).collect()).into_iter().take(4).collect();
    if seeds.is_empty() {
        return shuffled(&c.random_songs(n as u32).unwrap_or_default());
    }
    let seed_ids: HashSet<String> = seeds.iter().map(|s| s.id.clone()).collect();
    let lists = par_map(&seeds, |s| similar_songs(c, s, 16));
    recommend::uniq(interleave(&lists)).into_iter().filter(|s| !seed_ids.contains(&s.id)).take(n).collect()
}

/// Albums that sound like the one you played most recently.
pub fn because_you_played(c: &Client) -> Option<(Album, Vec<Album>)> {
    let seed_ref = c.album_list("recent", 1, 0).ok()?.into_iter().next()?;
    let seed = c.album(&seed_ref.id).ok()?;
    if seed.song.is_empty() {
        return None;
    }
    let picks: Vec<Song> = shuffled(&seed.song).into_iter().take(3).collect();
    let songs = interleave(&par_map(&picks, |s| similar_songs(c, s, 30)));
    // rank albums by how many neighbours they contributed
    let mut tally: HashMap<String, (usize, Song)> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for s in songs {
        let Some(aid) = s.album_id.clone() else { continue };
        if aid == seed.id {
            continue;
        }
        let e = tally.entry(aid.clone()).or_insert_with(|| {
            order.push(aid.clone());
            (0, s.clone())
        });
        e.0 += 1;
    }
    order.sort_by(|a, b| tally[b].0.cmp(&tally[a].0));
    let albums: Vec<Album> = order
        .into_iter()
        .take(12)
        .map(|id| {
            let s = &tally[&id].1;
            Album {
                id,
                name: s.album.clone().unwrap_or_else(|| "Unknown album".into()),
                artist: s.artist.clone(),
                artist_id: s.artist_id.clone(),
                cover_art: s.cover_art.clone(),
                year: s.year,
                ..Default::default()
            }
        })
        .collect();
    (albums.len() >= 3).then_some((seed, albums))
}

/// Your most played artists, as full artist entries (with artwork).
pub fn top_artists(c: &Client, n: usize) -> Vec<Artist> {
    let fav = favourite_artists(c, n);
    let all = c.artists().unwrap_or_default();
    let by_id: HashMap<&str, &Artist> = all.iter().map(|a| (a.id.as_str(), a)).collect();
    fav.into_iter()
        .map(|f| by_id.get(f.id.as_str()).map(|a| (*a).clone()).unwrap_or(Artist { id: f.id, name: f.name, ..Default::default() }))
        .collect()
}

pub struct Spotlight {
    pub artist: Artist,
    pub info: ArtistInfo,
    pub top: Vec<Song>,
}

/// One of your favourite artists (a different one each day) with bio and top songs.
pub fn artist_spotlight(c: &Client) -> Option<Spotlight> {
    let fav = favourite_artists(c, 8);
    let pick = fav.get((day_seed() as usize) % fav.len().max(1))?.clone();
    let ArtistRef { id, name } = pick;
    let (artist, info, top) = std::thread::scope(|s| {
        let a = s.spawn(|| c.artist(&id).unwrap_or(Artist { id: id.clone(), name: name.clone(), ..Default::default() }));
        let i = s.spawn(|| c.artist_info(&id).unwrap_or_default());
        let t = s.spawn(|| c.top_songs(&name, 5).unwrap_or_default());
        (a.join().ok(), i.join().ok(), t.join().ok())
    });
    let artist = artist?;
    let mut top = top.unwrap_or_default();
    if top.len() < 3
        && let Some(album) = artist.album.first()
    {
        top = c.album(&album.id).map(|a| a.song.into_iter().take(5).collect()).unwrap_or(top);
    }
    top.truncate(5);
    Some(Spotlight { artist, info: info.unwrap_or_default(), top })
}

#[derive(Clone, Debug)]
pub struct Decade {
    pub label: String,
    pub from: i32,
    pub to: i32,
    pub covers: Vec<String>,
}

fn this_year() -> i32 {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0) as i64;
    civil_from_days(days).0
}

/// Days since 1970-01-01 → (year, month, day).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// Decades your library covers, newest first, each with a few covers.
pub fn decades(c: &Client) -> Vec<Decade> {
    let mut starts = Vec::new();
    let mut y = this_year() / 10 * 10;
    while y >= 1950 {
        starts.push(y);
        y -= 10;
    }
    par_map(&starts, |&y| {
        let albums = c.album_list_by("byYear", 12, None, Some((y, y + 9))).unwrap_or_default();
        // servers that ignore the range return everything: keep albums actually from the decade
        let in_range: Vec<Album> = albums.into_iter().filter(|a| a.year.is_some_and(|ay| ay >= y && ay <= y + 9)).collect();
        if in_range.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        let covers: Vec<String> = shuffled(&in_range).into_iter().filter_map(|a| a.cover_art).filter(|c| seen.insert(c.clone())).take(4).collect();
        let label = if y >= 2000 { format!("{y}s") } else { format!("{}s", y % 100) };
        Some(Decade { label, from: y, to: y + 9, covers })
    })
    .into_iter()
    .flatten()
    .collect()
}

/// Songs from a decade, for the decade tiles.
pub fn decade_songs(c: &Client, d: &Decade) -> Vec<Song> {
    let songs = c.random_songs_by(80, None, Some((d.from, d.to))).unwrap_or_default();
    songs.into_iter().filter(|s| s.year.is_none_or(|y| y >= d.from && y <= d.to)).take(60).collect()
}

/// For each of your top genres (by what you play), a row of albums.
pub fn genre_spotlights(c: &Client, count: usize) -> Vec<(String, Vec<Album>)> {
    let genres = c.genres().unwrap_or_default();
    let frequent = c.album_list("frequent", 40, 0).unwrap_or_default();
    let mut played: HashMap<String, f64> = HashMap::new();
    for a in &frequent {
        if let Some(g) = &a.genre {
            *played.entry(g.clone()).or_default() += (2. + a.play_count.unwrap_or(0) as f64).log2();
        }
    }
    let mut ranked = genres;
    ranked.sort_by(|a, b| played.get(&b.value).unwrap_or(&0.).total_cmp(played.get(&a.value).unwrap_or(&0.)).then(b.song_count.cmp(&a.song_count)));
    let top: Vec<String> = ranked.into_iter().take(count).map(|g| g.value).collect();
    par_map(&top, |g| {
        (g.clone(), shuffled(&c.album_list_by("byGenre", 40, Some(g), None).unwrap_or_default()).into_iter().take(12).collect::<Vec<_>>())
    })
    .into_iter()
    .filter(|(_, a)| a.len() >= 3)
    .collect()
}

/// Recently added albums by artists you already play.
pub fn new_from_favourites(c: &Client) -> Vec<Album> {
    let ids: HashSet<String> = favourite_artists(c, 20).into_iter().map(|a| a.id).collect();
    c.album_list("newest", 80, 0)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.artist_id.as_ref().is_some_and(|id| ids.contains(id)))
        .take(12)
        .collect()
}

/// Albums in the library that have never been played.
pub fn discover(c: &Client) -> Vec<Album> {
    c.album_list("random", 120, 0).unwrap_or_default().into_iter().filter(|a| a.play_count.unwrap_or(0) == 0).take(12).collect()
}

/// Old favourites you haven't played for 45+ days.
pub fn rediscover(c: &Client) -> Vec<Album> {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0) as i64 - 45;
    let (y, m, d) = civil_from_days(days);
    let cutoff = format!("{y:04}-{m:02}-{d:02}");
    c.album_list("frequent", 80, 0)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.played.as_deref().is_some_and(|p| p < cutoff.as_str()))
        .take(12)
        .collect()
}

/// Similar artists to your current favourite.
pub fn because_you_listen(c: &Client) -> Option<(String, Vec<Artist>)> {
    let top = favourite_artists(c, 1).into_iter().next()?;
    let artists = recommend::similar_artists(c, &top.id, &top.name, 12);
    (!artists.is_empty()).then_some((top.name, artists))
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates() {
        assert_eq!(super::civil_from_days(0), (1970, 1, 1));
        assert_eq!(super::civil_from_days(20773), (2026, 11, 16));
    }
}
