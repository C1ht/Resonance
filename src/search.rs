//! Search ranking. Navidrome's search3 finds the right things but returns them in
//! no useful order (by title or name, not by how well they match), repeats the same
//! song from every album it's on, and finds nothing at all after a typo. This module
//! re-ranks what the server returns: how well the query matches the name, then how
//! much you play it, minus "slowed / sped up / skit" variants you didn't ask for.

use std::collections::HashMap;

use crate::api::{Album, Artist, Playlist, SearchResult, Song};

/// Folds text for matching: lower case, accents removed, punctuation as spaces.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true;
    for c in s.chars() {
        let mapped: &str = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' => "a",
            'æ' | 'Æ' => "ae",
            'ç' | 'ć' | 'č' | 'Ç' | 'Ć' | 'Č' => "c",
            'ď' | 'đ' | 'Ď' | 'Đ' | 'ð' => "d",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' | 'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ě' => "e",
            'ğ' | 'Ğ' => "g",
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' | 'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' | 'İ' => "i",
            'ł' | 'ľ' | 'Ł' | 'Ľ' => "l",
            'ñ' | 'ń' | 'ň' | 'Ñ' | 'Ń' | 'Ň' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ő' => "o",
            'œ' | 'Œ' => "oe",
            'ř' | 'Ř' => "r",
            'ś' | 'š' | 'ş' | 'Ś' | 'Š' | 'Ş' => "s",
            'ß' => "ss",
            'ť' | 'ţ' | 'Ť' | 'Ţ' => "t",
            'þ' | 'Þ' => "th",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' | 'Ű' => "u",
            'ý' | 'ÿ' | 'Ý' => "y",
            'ź' | 'ż' | 'ž' | 'Ź' | 'Ż' | 'Ž' => "z",
            // Ke$ha, A$AP: people type an s
            '$' => "s",
            '&' => " and ",
            // apostrophes join (don't → dont), other punctuation separates
            '\'' | '’' | '`' => "",
            _ => {
                if c.is_alphanumeric() {
                    for l in c.to_lowercase() {
                        out.push(l);
                    }
                    space = false;
                } else if !space {
                    out.push(' ');
                    space = true;
                }
                continue;
            }
        };
        for m in mapped.chars() {
            if m == ' ' {
                if !space {
                    out.push(' ');
                    space = true;
                }
            } else {
                out.push(m);
                space = false;
            }
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// A folded query.
pub struct Query {
    text: String,
    words: Vec<String>,
}

impl Query {
    pub fn new(q: &str) -> Self {
        let text = fold(q);
        let words = text.split(' ').filter(|w| !w.is_empty()).map(String::from).collect();
        Self { text, words }
    }
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
    fn has(&self, word: &str) -> bool {
        self.words.iter().any(|w| word.starts_with(w.as_str()) && w.len() >= 3)
    }
}

/// Edit distance (with adjacent swaps) between two short words.
fn distance(a: &[char], b: &[char]) -> usize {
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[n][m]
}

/// Whether a typed word is a near miss for (the start of) a field word.
fn close(q: &str, w: &str) -> bool {
    let q: Vec<char> = q.chars().collect();
    let allowed = match q.len() {
        0..=3 => return false,
        4..=5 => 1,
        _ => 2,
    };
    let w: Vec<char> = w.chars().collect();
    // compare against the field word cut to about the typed length (the word may
    // still be half typed), trying one shorter and one longer for dropped/extra letters
    (q.len().saturating_sub(1)..=q.len() + 1).any(|l| distance(&q, &w[..l.min(w.len())]) <= allowed)
}

/// How well the query matches one (folded) field, 0 to 1.
fn field(q: &Query, f: &str, fuzzy: bool) -> f32 {
    if q.words.is_empty() || f.is_empty() {
        return 0.;
    }
    if f == q.text {
        return 1.;
    }
    let fw: Vec<&str> = f.split(' ').collect();
    let all_prefix = || q.words.iter().all(|w| fw.iter().any(|x| x.starts_with(w.as_str())));
    let base = if f.starts_with(&q.text) {
        // a whole first word beats half of one ("money" → "Money Honey" over "Moneybagg")
        if f.as_bytes().get(q.text.len()) == Some(&b' ') { 0.88 } else { 0.84 }
    } else if f.contains(&format!(" {}", q.text)) {
        0.74
    } else if all_prefix() {
        0.66
    } else if q.words.iter().all(|w| f.contains(w.as_str())) {
        0.42
    } else if fuzzy && q.words.iter().all(|w| fw.iter().any(|x| x.starts_with(w.as_str()) || close(w, x))) {
        0.36
    } else {
        return 0.;
    };
    // shorter names that are mostly the query come first ("Money" over "Money for Nothing")
    let cover = (q.text.len() as f32 / f.len() as f32).min(1.);
    base * (0.82 + 0.18 * cover)
}

/// Whether every query word starts some word of these fields, with at least one in `main`.
fn spread(q: &Query, main: &str, others: &[&str]) -> bool {
    let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let mw = words(main);
    let ow: Vec<String> = others.iter().flat_map(|s| words(s)).collect();
    let in_main = |w: &str| mw.iter().any(|x| x.starts_with(w));
    let in_other = |w: &str| ow.iter().any(|x| x.starts_with(w));
    q.words.len() > 1
        && !q.words.iter().all(|w| in_other(w))
        && q.words.iter().any(|w| in_main(w))
        && q.words.iter().all(|w| in_main(w) || in_other(w))
}

/// The best match among credited artists (each name on its own, so "Ye" is an exact
/// match on "Kanye West & Ye"). Typing an artist's exact name ranks their songs and
/// albums right after exact title matches.
fn credits(q: &Query, names: &[&str], fuzzy: bool) -> f32 {
    let best = names.iter().map(|n| field(q, &fold(n), fuzzy)).fold(0., f32::max);
    if best >= 0.999 { 0.8 } else { best * 0.5 }
}

/// Splits a title into the song's name and its notes: "Song (feat. X)",
/// "Song [Slowed]", "Song - Remastered 2011", "Song ft. X". The notes still count,
/// but like an artist credit, not as the name.
fn split_notes(title: &str) -> (&str, &str) {
    let lower = title.to_ascii_lowercase();
    let cut = ["(", "[", " - ", " feat. ", " ft. ", " featuring "].iter().filter_map(|p| lower.find(p)).filter(|&i| i > 0).min();
    match cut {
        Some(i) => (&title[..i], &title[i..]),
        None => (title, ""),
    }
}

/// Versions people rarely mean unless they type the word: (word, penalty).
const VARIANTS: &[(&str, f32)] = &[
    ("slowed", 14.),
    ("sped", 14.),
    ("speed", 10.),
    ("nightcore", 14.),
    ("reverb", 12.),
    ("8d", 12.),
    ("karaoke", 14.),
    ("instrumental", 12.),
    ("acapella", 12.),
    ("skit", 12.),
    ("interlude", 6.),
    ("intermission", 8.),
    ("intro", 5.),
    ("outro", 5.),
    ("remix", 7.),
    ("live", 7.),
    ("demo", 6.),
    ("acoustic", 5.),
    ("edited", 4.),
    ("clean", 4.),
    ("remastered", 2.),
    ("remaster", 2.),
];

fn variant_penalty(q: &Query, folded_title: &str) -> f32 {
    // a one-word title ("Live", "Clean") is a song name, except the album filler
    let single = !folded_title.contains(' ');
    folded_title
        .split(' ')
        .filter_map(|w| VARIANTS.iter().find(|(v, _)| *v == w))
        .filter(|(v, _)| !q.has(v) && (!single || matches!(*v, "intro" | "outro" | "skit" | "interlude" | "intermission")))
        .map(|(_, p)| p)
        .sum::<f32>()
        .min(18.)
}

fn plays(n: Option<u32>) -> f32 {
    ((n.unwrap_or(0) as f32) + 1.).log2() * 1.6
}

fn song_score(q: &Query, s: &Song, fuzzy: bool) -> f32 {
    let (title, feat) = split_notes(&s.title);
    let title = fold(title);
    let mut names: Vec<&str> = vec![s.artist_name(), feat];
    names.extend(s.artists.iter().map(|a| a.name.as_str()));
    let artist = fold(&names.join(" "));
    let album = fold(s.album.as_deref().unwrap_or(""));
    let m = field(q, &title, fuzzy).max(credits(q, &names, fuzzy)).max(field(q, &album, fuzzy) * 0.4).max(if spread(q, &title, &[&artist, &album]) {
        0.64
    } else {
        0.
    });
    if m == 0. {
        return 0.;
    }
    let pop = plays(s.play_count).min(11.) + if s.starred.is_some() { 4. } else { 0. } + s.user_rating.unwrap_or(0) as f32;
    m * 100. + pop - variant_penalty(q, &fold(&s.title))
}

fn album_score(q: &Query, a: &Album, fuzzy: bool) -> f32 {
    let name = fold(&a.name);
    let mut names: Vec<&str> = vec![a.artist_name()];
    names.extend(a.artists.iter().map(|x| x.name.as_str()));
    let artist = fold(&names.join(" "));
    let m = field(q, &name, fuzzy).max(credits(q, &names, fuzzy) * 0.98).max(if spread(q, &name, &[&artist]) { 0.64 } else { 0. });
    if m == 0. {
        return 0.;
    }
    let pop = plays(a.play_count).min(9.) + if a.starred.is_some() { 4. } else { 0. };
    m * 100. + pop - variant_penalty(q, &name)
}

fn artist_score(q: &Query, a: &Artist, fuzzy: bool) -> f32 {
    let m = field(q, &fold(&a.name), fuzzy);
    if m == 0. {
        return 0.;
    }
    let albums = ((a.album_count.unwrap_or(0) as f32) + 1.).ln() * 2.5;
    m * 100. + albums.min(8.) + if a.starred.is_some() { 4. } else { 0. }
}

/// Key for "the same recording": the title without version notes, the artist, and
/// the length in 4-second buckets.
fn song_key(s: &Song) -> String {
    let t = fold(&s.title);
    let t: Vec<&str> = t
        .split(' ')
        .filter(|w| !matches!(*w, "album" | "version" | "explicit" | "edited" | "clean" | "remastered" | "remaster" | "original"))
        .collect();
    format!("{}|{}|{}", t.join(" "), fold(s.artist_name()), s.duration.unwrap_or(0) / 4)
}

/// The best single match, shown big at the top.
#[derive(Clone)]
pub enum Top {
    Artist(Artist),
    Album(Album),
    Song(Song),
    Playlist(Playlist),
}

#[derive(Clone, Default)]
pub struct Ranked {
    pub top: Option<Top>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub songs: Vec<Song>,
    pub playlists: Vec<Playlist>,
    /// Nothing matched as typed; these are close spellings.
    pub fuzzy: bool,
}

impl Ranked {
    pub fn is_empty(&self) -> bool {
        self.artists.is_empty() && self.albums.is_empty() && self.songs.is_empty() && self.playlists.is_empty()
    }
}

fn sort_by_score<T>(items: Vec<T>, score: impl Fn(&T) -> f32, keep_unmatched: bool) -> Vec<(f32, T)> {
    let mut v: Vec<(f32, T)> = items.into_iter().map(|x| (score(&x), x)).filter(|(s, _)| keep_unmatched || *s > 0.).collect();
    // stable: equal scores keep the server's order
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v
}

/// Ranks a server result (plus your playlists, matched by name) for `query`.
/// `strict` drops anything the query doesn't visibly match: used when the
/// results came from a broader query (typo fallback, or filtering the previous
/// query's results while the new ones load).
pub fn rank(query: &str, r: &SearchResult, playlists: &[Playlist], strict: bool, fuzzy: bool) -> Ranked {
    rank_with(query, r, playlists, strict, fuzzy, &[])
}

/// [`rank`], with `popular` (an artist's top song ids, most popular first) lifted up.
pub fn rank_with(query: &str, r: &SearchResult, playlists: &[Playlist], strict: bool, fuzzy: bool, popular: &[String]) -> Ranked {
    let q = Query::new(query);
    if q.is_empty() {
        return Ranked::default();
    }
    // the server matched things we can't see (composer, comments…): keep them, last
    let artists = sort_by_score(r.artist.clone(), |a| artist_score(&q, a, fuzzy), !strict);
    let albums = sort_by_score(r.album.clone(), |a| album_score(&q, a, fuzzy), !strict);
    let mut albums = albums;
    let mut seen_al: HashMap<String, ()> = HashMap::new();
    albums.retain(|(_, a)| seen_al.insert(format!("{}|{}|{:?}", fold(&a.name), fold(a.artist_name()), a.year), ()).is_none());
    let lift = |s: &Song| popular.iter().position(|id| *id == s.id).map_or(0., |i| 24. - i as f32);
    let mut songs = sort_by_score(r.song.clone(), |s| song_score(&q, s, fuzzy) + lift(s), !strict);
    // one row per recording: keep the best-scoring copy
    let mut seen: HashMap<String, ()> = HashMap::new();
    songs.retain(|(_, s)| seen.insert(song_key(s), ()).is_none());
    let pls = sort_by_score(playlists.to_vec(), |p| field(&q, &fold(&p.name), fuzzy) * 100., false);
    let pls: Vec<(f32, Playlist)> = pls.into_iter().filter(|(s, _)| *s >= 40.).collect();

    // the top result: the best of each kind, artists first on a near tie (typing a
    // name usually means the artist), and only if it really matches
    let mut top: Option<(f32, Top)> = None;
    let mut consider = |score: f32, bias: f32, t: Top| {
        let s = score + bias;
        if score >= if fuzzy { 30. } else { 55. } && top.as_ref().is_none_or(|(b, _)| s > *b) {
            top = Some((s, t));
        }
    };
    if let Some((s, a)) = artists.first() {
        consider(*s, 4., Top::Artist(a.clone()));
    }
    if let Some((s, a)) = albums.first() {
        consider(*s, 1., Top::Album(a.clone()));
    }
    if let Some((s, x)) = songs.first() {
        consider(*s, 0., Top::Song(x.clone()));
    }
    if let Some((s, p)) = pls.first() {
        consider(*s, -2., Top::Playlist(p.clone()));
    }
    Ranked {
        top: top.map(|(_, t)| t),
        artists: artists.into_iter().map(|x| x.1).collect(),
        albums: albums.into_iter().map(|x| x.1).collect(),
        songs: songs.into_iter().map(|x| x.1).collect(),
        playlists: pls.into_iter().map(|x| x.1).collect(),
        fuzzy,
    }
}

/// Broader queries to try when nothing matches (probably a typo): each long word
/// cut shorter, step by step, down to its first three letters. Navidrome matches
/// word starts, so "travs" → "trav" finds Travis; the ranking then keeps only
/// close spellings.
pub fn loosen(query: &str) -> Vec<String> {
    let q = Query::new(query);
    let longest = q.words.iter().map(|w| w.chars().count()).max().unwrap_or(0);
    if longest < 4 {
        return vec![];
    }
    let mut out: Vec<String> = Vec::new();
    for cut in 1..=longest - 3 {
        let s = q
            .words
            .iter()
            .map(|w| {
                let n = w.chars().count();
                let keep = if n > 3 { (n - cut).max(3) } else { n };
                w.chars().take(keep).collect::<String>()
            })
            .collect::<Vec<_>>()
            .join(" ");
        if out.last() != Some(&s) {
            out.push(s);
        }
    }
    out.truncate(3);
    if let Some(last) = out.last().cloned() {
        // finally just the first three letters of every word
        let three = q.words.iter().map(|w| w.chars().take(3).collect::<String>()).collect::<Vec<_>>().join(" ");
        if three != last {
            out.push(three);
        }
    }
    out
}

/// What the server found for a query. `fuzzy`: nothing matched as typed, so this
/// came from a [`loosen`]ed query and should be ranked strictly with typo matching.
#[derive(Clone)]
pub struct Found {
    pub result: SearchResult,
    pub fuzzy: bool,
}

/// How many of each kind to ask for: generous, since the server's order is
/// useless and we pick the best ourselves (a few hundred KB, ~0.4 s on Navidrome).
const ARTISTS: u32 = 30;
const ALBUMS: u32 = 50;
const SONGS: u32 = 150;

/// Searches, falling back to looser spellings when nothing matches.
pub fn find(c: &crate::api::Client, query: &str) -> anyhow::Result<Found> {
    let r = c.search_counts(query, ARTISTS, ALBUMS, SONGS)?;
    if !(r.artist.is_empty() && r.album.is_empty() && r.song.is_empty()) {
        return Ok(Found { result: r, fuzzy: false });
    }
    for loose in loosen(query) {
        // a broad prefix returns lots; ask for more so the close spellings are in there
        let r = c.search_counts(&loose, 80, 80, 250)?;
        let k = rank(query, &r, &[], true, true);
        if !k.is_empty() {
            return Ok(Found { result: r, fuzzy: true });
        }
    }
    Ok(Found { result: r, fuzzy: false })
}

// ---- recent searches -------------------------------------------------------

const HISTORY: &str = "search_history.json";

/// Searches you followed up on (opened a result, played one, pressed Enter), newest first.
pub fn recent() -> Vec<String> {
    crate::config::load(HISTORY)
}

pub fn remember(query: &str) {
    let q = query.trim();
    if q.chars().count() < 2 {
        return;
    }
    let mut v = recent();
    v.retain(|x| fold(x) != fold(q));
    v.insert(0, q.to_string());
    v.truncate(10);
    crate::config::save(HISTORY, &v);
}

pub fn forget(query: &str) {
    let mut v = recent();
    v.retain(|x| x != query);
    crate::config::save(HISTORY, &v);
}

pub fn forget_all() {
    crate::config::save(HISTORY, &Vec::<String>::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, plays: u32) -> Song {
        Song {
            id: format!("{title}{artist}{plays}"),
            title: title.into(),
            artist: Some(artist.into()),
            play_count: Some(plays),
            duration: Some(200),
            ..Default::default()
        }
    }

    #[test]
    fn folds() {
        assert_eq!(fold("Beyoncé – Déjà Vu!"), "beyonce deja vu");
        assert_eq!(fold("Ke$ha"), "kesha");
        assert_eq!(fold("Don't Stop"), "dont stop");
        assert_eq!(fold("  A&B  "), "a and b");
    }

    #[test]
    fn exact_and_prefix_beat_contains() {
        let q = Query::new("money");
        assert!(field(&q, "money", false) > field(&q, "money honey", false));
        assert!(field(&q, "money honey", false) > field(&q, "all money", false));
        assert!(field(&q, "money honey", false) > field(&q, "moneybagg", false));
        assert_eq!(field(&q, "honey", false), 0.);
    }

    #[test]
    fn artist_wins_top_and_feat_songs_drop() {
        let r = SearchResult {
            artist: vec![
                Artist { id: "1".into(), name: "Travis Barker".into(), album_count: Some(1), ..Default::default() },
                Artist { id: "2".into(), name: "Travis Scott".into(), album_count: Some(12), ..Default::default() },
            ],
            album: vec![],
            song: vec![
                song("Circle The Drain", "Katy Perry", 0),
                song("FATHER (feat. Travis Scott)", "Kanye West", 0),
                song("SICKO MODE", "Travis Scott", 40),
            ],
        };
        let k = rank("travis", &r, &[], false, false);
        assert!(matches!(k.top, Some(Top::Artist(ref a)) if a.name == "Travis Scott"));
        assert_eq!(k.songs[0].title, "SICKO MODE");
        assert_eq!(k.songs.last().unwrap().title, "Circle The Drain");
    }

    #[test]
    fn variants_and_duplicates() {
        let r = SearchResult {
            song: vec![
                song("Skit #1 (Kanye West/Late Registration)", "Kanye West", 0),
                song("KING", "Kanye West", 3),
                song("KING", "Kanye West", 1),
                song("Stronger", "Kanye West", 9),
            ],
            ..Default::default()
        };
        let k = rank("kanye west", &r, &[], false, false);
        let titles: Vec<&str> = k.songs.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles.iter().filter(|t| **t == "KING").count(), 1);
        assert_eq!(*titles.last().unwrap(), "Skit #1 (Kanye West/Late Registration)");
        assert_eq!(titles[0], "Stronger");
    }

    #[test]
    fn typos() {
        assert!(close("travs", "travis"));
        assert!(close("radiohed", "radiohead"));
        assert!(!close("tra", "trap"));
        assert_eq!(loosen("travs"), vec!["trav", "tra"]);
        assert!(loosen("ye").is_empty());
        let r = SearchResult { artist: vec![Artist { id: "2".into(), name: "Travis Scott".into(), ..Default::default() }], ..Default::default() };
        assert_eq!(rank("travs", &r, &[], true, true).artists.len(), 1);
        assert_eq!(rank("zzzz", &r, &[], true, true).artists.len(), 0);
    }

    #[test]
    fn spread_across_title_and_artist() {
        let r = SearchResult { song: vec![song("Stronger", "Britney Spears", 20), song("Stronger", "Kanye West", 0)], ..Default::default() };
        let k = rank("kanye stronger", &r, &[], true, false);
        assert_eq!(k.songs.len(), 1);
        assert_eq!(k.songs[0].artist.as_deref(), Some("Kanye West"));
    }

    /// Prints the ranking for real queries against the configured server:
    /// `RESONANCE_SEARCH_LIVE="travis,kanye west,travs" cargo test search_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn search_live() {
        let Ok(qs) = std::env::var("RESONANCE_SEARCH_LIVE") else { return };
        let session: crate::config::Session = crate::config::load("session.json");
        let c = crate::api::Client::new(session.active_server().expect("a server").clone());
        for q in qs.split(',') {
            let f = find(&c, q).unwrap();
            let k = rank(q, &f.result, &[], f.fuzzy, f.fuzzy);
            let top = match &k.top {
                Some(Top::Artist(a)) => format!("artist {}", a.name),
                Some(Top::Album(a)) => format!("album {} / {}", a.name, a.artist_name()),
                Some(Top::Song(s)) => format!("song {} / {}", s.title, s.artist_name()),
                Some(Top::Playlist(p)) => format!("playlist {}", p.name),
                None => "-".into(),
            };
            println!("== {q:?}{}  top: {top}", if f.fuzzy { " (fuzzy)" } else { "" });
            println!("  AR {:?}", k.artists.iter().take(6).map(|a| a.name.as_str()).collect::<Vec<_>>());
            println!("  AL {:?}", k.albums.iter().take(6).map(|a| format!("{} / {}", a.name, a.artist_name())).collect::<Vec<_>>());
            println!("  SO {:?}", k.songs.iter().take(10).map(|s| format!("{} / {}", s.title, s.artist_name())).collect::<Vec<_>>());
        }
    }
}
