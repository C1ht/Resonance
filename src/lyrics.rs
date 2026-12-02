//! Lyrics resolution, in order of preference:
//!   1. synced lyrics from the server (embedded tags / .lrc files via OpenSubsonic)
//!   2. synced lyrics from LRCLIB (online lookup)
//!   3. plain lyrics from the server
//!   4. plain lyrics from LRCLIB
//! Plain text that actually contains LRC timestamps is parsed as synced.
//! Word timing comes from enhanced-LRC tags or OpenSubsonic cues; when only
//! line timing exists it is estimated so every line still sweeps word by word.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::api::{Client, Song};

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub start: f64, // ms
    pub end: f64,
    pub text: String, // includes trailing whitespace
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: Option<f64>, // ms
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lyrics {
    pub synced: bool,
    /// Added to playback time (ms).
    pub offset: f64,
    pub lines: Vec<Line>,
    pub source: Source,
    /// Word timing came from the file (not estimated).
    pub exact_words: bool,
    /// Estimated word timing has been matched to the song's audio.
    pub audio_words: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Server,
    Lrclib,
}

static TS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]").unwrap());
static WORD_TS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?>").unwrap());
static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\[(ar|ti|al|au|by|length|re|ve|la|#):").unwrap());
static OFFSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\[offset:\s*([+-]?\d+)\]").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

fn to_ms(c: &regex::Captures) -> f64 {
    let m: f64 = c[1].parse().unwrap_or(0.);
    let s: f64 = c[2].parse().unwrap_or(0.);
    let f = c.get(3).map(|f| {
        let mut d = f.as_str().to_string();
        while d.len() < 3 {
            d.push('0');
        }
        d[..3].parse::<f64>().unwrap_or(0.)
    });
    m * 60000. + s * 1000. + f.unwrap_or(0.)
}

/// Enhanced-LRC word tags: "<00:12.00>Hold <00:12.40>the <00:12.70>lantern<00:13.50>".
fn parse_word_tags(body: &str) -> (String, Vec<(f64, Option<f64>, String)>) {
    let marks: Vec<_> = WORD_TS.captures_iter(body).collect();
    let plain = SPACES.replace_all(&WORD_TS.replace_all(body, ""), " ").trim().to_string();
    if marks.is_empty() {
        return (plain, vec![]);
    }
    let mut words: Vec<(f64, Option<f64>, String)> = Vec::new();
    for (i, m) in marks.iter().enumerate() {
        let whole = m.get(0).unwrap();
        let from = whole.end();
        let to = marks.get(i + 1).map(|n| n.get(0).unwrap().start()).unwrap_or(body.len());
        let text = &body[from..to];
        let start = to_ms(m);
        if !text.trim().is_empty() {
            words.push((start, None, text.to_string()));
        } else if let Some(last) = words.last_mut() {
            last.1 = Some(start); // trailing tag = end of the previous word
        }
    }
    (plain, words)
}

/// Fills in missing word end times and keeps everything monotonic.
fn finalise(lines: &mut [Line], raw_ends: &[Vec<Option<f64>>]) {
    let starts: Vec<Option<f64>> = lines.iter().map(|l| l.start).collect();
    for (i, l) in lines.iter_mut().enumerate() {
        let next_line = starts.get(i + 1).copied().flatten();
        let n = l.words.len();
        for k in 0..n {
            let next = if k + 1 < n { Some(l.words[k + 1].start) } else { None };
            let raw = raw_ends.get(i).and_then(|v| v.get(k)).copied().flatten();
            let s = l.words[k].start;
            l.words[k].end = match raw {
                Some(e) if next.is_none_or(|nx| e <= nx) => e,
                _ => next.unwrap_or_else(|| next_line.unwrap_or(s + 1500.).min(s + 1500.)),
            };
        }
    }
}

/// Parses LRC text. Returns synced lyrics when timestamps are present.
pub fn parse_lrc(text: &str) -> (bool, f64, Vec<Line>) {
    let mut offset = 0.;
    let mut timed: Vec<(Line, Vec<Option<f64>>)> = Vec::new();
    let mut plain = Vec::new();
    for raw in text.lines() {
        if let Some(c) = OFFSET.captures(raw) {
            offset = c[1].parse().unwrap_or(0.);
            continue;
        }
        if META.is_match(raw) {
            continue;
        }
        let stamps: Vec<f64> = TS.captures_iter(raw).map(|c| to_ms(&c)).collect();
        let body = TS.replace_all(raw, "");
        let (value, words) = parse_word_tags(&body);
        if let Some(&first) = stamps.first() {
            for &start in &stamps {
                // the same line can carry several timestamps (repeated chorus)
                let shift = start - first;
                let ws = words.iter().map(|(s, _, t)| Word { start: s + shift, end: 0., text: t.clone() }).collect();
                let ends = words.iter().map(|(_, e, _)| e.map(|e| e + shift)).collect();
                timed.push((Line { start: Some(start), text: value.clone(), words: ws }, ends));
            }
        } else {
            plain.push(Line { start: None, text: value, words: vec![] });
        }
    }
    if timed.len() >= 2 {
        timed.sort_by(|a, b| a.0.start.partial_cmp(&b.0.start).unwrap_or(std::cmp::Ordering::Equal));
        let ends: Vec<_> = timed.iter().map(|t| t.1.clone()).collect();
        let mut lines: Vec<Line> = timed.into_iter().map(|t| t.0).collect();
        finalise(&mut lines, &ends);
        return (true, offset, lines);
    }
    let lines = if plain.is_empty() { timed.into_iter().map(|t| Line { start: None, ..t.0 }).collect() } else { plain };
    (false, 0., lines)
}

/// Roughly how many sung syllables a word has: vowel groups for alphabetic
/// scripts (a silent final "e" doesn't count), one per character for
/// Chinese, Japanese and Korean, one per digit.
pub fn syllables(word: &str) -> f32 {
    let w: Vec<char> = word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    if w.is_empty() {
        return 0.;
    }
    let cjk = |c: char| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF);
    let vowel = |c: char| "aeiouyæøåäöüëïéèêáàâíìîóòôúùûœãõ".contains(c);
    let mut n: f32 = 0.;
    let mut prev_vowel = false;
    for &c in &w {
        if cjk(c) || c.is_ascii_digit() {
            n += 1.;
            prev_vowel = false;
        } else {
            let v = vowel(c);
            if v && !prev_vowel {
                n += 1.;
            }
            prev_vowel = v;
        }
    }
    // "make", "time": the final e is silent ("the", "be", "little" keep theirs)
    let len = w.len();
    if n > 1. && len > 2 && w[len - 1] == 'e' && !vowel(w[len - 2]) && w[len - 2] != 'l' {
        n -= 1.;
    }
    n.max(1.)
}

/// How long a word tends to be sung, relative to the others in its line:
/// mostly its syllables; the line's last word and words before a comma are
/// held longer.
pub fn word_weight(text: &str, last: bool) -> f32 {
    let syl = syllables(text);
    if syl == 0. {
        return 0.4; // a dash or other punctuation on its own
    }
    let mut w = syl + 0.35;
    let t = text.trim_end();
    if last {
        w *= 1.6;
    } else if t.ends_with([',', ';', ':', '-', '–', '—']) || t.ends_with("...") || t.ends_with('…') {
        w *= 1.3;
    }
    w
}

/// Splits a line into words, each keeping its trailing whitespace.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if !ch.is_whitespace() && cur.ends_with(char::is_whitespace) {
            out.push(std::mem::take(&mut cur));
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    } else if let Some(last) = out.last_mut() {
        last.push_str(&cur);
    }
    out
}

/// Spreads a line's words over its duration by their syllables, for lyrics
/// that only have line timing. The line is assumed to be sung at a natural
/// pace (not stretched over a long gap before the next line). When the song's
/// audio is available, [`crate::vocals`] refines this.
pub fn estimate_words(lines: &mut [Line]) {
    let starts: Vec<Option<f64>> = lines.iter().map(|l| l.start).collect();
    for (i, l) in lines.iter_mut().enumerate() {
        let Some(start) = l.start else { continue };
        if !l.words.is_empty() || l.text.trim().is_empty() {
            continue;
        }
        let tokens = tokens(&l.text);
        if tokens.is_empty() {
            continue;
        }
        let next = starts[i + 1..].iter().flatten().copied().find(|n| *n > start);
        let n = tokens.len();
        let weights: Vec<f64> = tokens.iter().enumerate().map(|(k, t)| word_weight(t, k + 1 == n) as f64).collect();
        let syl: f64 = tokens.iter().map(|t| syllables(t) as f64).sum();
        let natural = 400. + syl * 230.;
        let span = next.map_or(natural, |n| (n - start - 100.).min(natural * 1.3)).max(400.);
        let total: f64 = weights.iter().sum();
        let mut t = start;
        l.words = tokens
            .into_iter()
            .zip(weights)
            .map(|(text, w)| {
                let d = span * w / total;
                let word = Word { start: t, end: t + d, text };
                t += d;
                word
            })
            .collect();
    }
}

// ---------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------

struct Found {
    synced: bool,
    offset: f64,
    lines: Vec<Line>,
    exact: bool,
}

fn has_content(f: &Found) -> bool {
    f.lines.iter().any(|l| !l.text.trim().is_empty())
}

/// What the server has: OpenSubsonic structured lyrics, else legacy getLyrics.
fn from_server(c: &Client, song: &Song) -> Vec<Found> {
    let mut out = Vec::new();
    if let Ok(body) = c.call("getLyricsBySongId", &[("id", song.id.clone())]) {
        for l in body.pointer("/lyricsList/structuredLyrics").and_then(Value::as_array).cloned().unwrap_or_default() {
            let synced = l.get("synced").and_then(Value::as_bool).unwrap_or(false);
            let offset = l.get("offset").and_then(Value::as_f64).unwrap_or(0.);
            let raw: Vec<(Option<f64>, String)> = l
                .get("line")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|x| (x.get("start").and_then(Value::as_f64), x.get("value").and_then(Value::as_str).unwrap_or("").to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if !synced {
                let joined = raw.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join("\n");
                if TS.is_match(&joined) {
                    let (s, o, lines) = parse_lrc(&joined);
                    let exact = lines.iter().any(|l| !l.words.is_empty());
                    out.push(Found { synced: s, offset: o, lines, exact });
                } else {
                    out.push(Found {
                        synced: false,
                        offset: 0.,
                        lines: raw.into_iter().map(|(_, t)| Line { start: None, text: t, words: vec![] }).collect(),
                        exact: false,
                    });
                }
                continue;
            }
            // enhanced-LRC tags left inside synced lines
            let mut ends = Vec::new();
            let mut lines: Vec<Line> = raw
                .into_iter()
                .map(|(start, value)| {
                    let (text, words) = parse_word_tags(&value);
                    ends.push(words.iter().map(|w| w.1).collect::<Vec<_>>());
                    Line { start, text, words: words.into_iter().map(|(s, _, t)| Word { start: s, end: 0., text: t }).collect() }
                })
                .collect();
            // OpenSubsonic word cues
            if let Some(cues) = l.get("cueLine").and_then(Value::as_array) {
                for (i, cl) in cues.iter().enumerate() {
                    let idx = cl.get("index").and_then(Value::as_u64).map(|x| x as usize).unwrap_or(i);
                    let Some(line) = lines.get_mut(idx) else { continue };
                    let list: Vec<&Value> = cl
                        .get("cue")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter(|q| q.get("start").is_some() && q.get("value").is_some()).collect())
                        .unwrap_or_default();
                    if list.is_empty() {
                        continue;
                    }
                    let line_end = cl.get("end").and_then(Value::as_f64);
                    let n = list.len();
                    line.words = list
                        .iter()
                        .enumerate()
                        .map(|(k, q)| {
                            let start = q["start"].as_f64().unwrap_or(0.);
                            let mut text = q["value"].as_str().unwrap_or("").to_string();
                            if k + 1 < n && !text.ends_with(char::is_whitespace) && line.text.contains(&format!("{text} ")) {
                                text.push(' ');
                            }
                            let end = q
                                .get("end")
                                .and_then(Value::as_f64)
                                .or_else(|| list.get(k + 1).and_then(|x| x["start"].as_f64()))
                                .or(line_end)
                                .unwrap_or(start + 1000.);
                            Word { start, end, text }
                        })
                        .collect();
                    if let Some(e) = ends.get_mut(idx) {
                        *e = line.words.iter().map(|w| Some(w.end)).collect();
                    }
                }
            }
            finalise(&mut lines, &ends);
            let exact = lines.iter().any(|l| !l.words.is_empty());
            out.push(Found { synced: true, offset, lines, exact });
        }
    }
    if out.is_empty()
        && let Ok(body) = c.call("getLyrics", &[("artist", song.artist.clone().unwrap_or_default()), ("title", song.title.clone())])
        && let Some(text) = body.pointer("/lyrics/value").and_then(Value::as_str).filter(|t| !t.trim().is_empty())
    {
        out.push(Found {
            synced: false,
            offset: 0.,
            lines: text.lines().map(|t| Line { start: None, text: t.to_string(), words: vec![] }).collect(),
            exact: false,
        });
    }
    out
}

static CLEAN_FEAT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s*[(\[](feat\.?|ft\.?|with)\s[^)\]]*[)\]]").unwrap());
static CLEAN_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s*-\s*(remaster(ed)?|live|mono|stereo)(\s.*)?$").unwrap());

fn clean(s: &str) -> String {
    CLEAN_SUFFIX.replace(&CLEAN_FEAT.replace_all(s, ""), "").trim().to_string()
}

fn lrclib_records(v: &Value) -> Vec<Found> {
    if v.get("instrumental").and_then(Value::as_bool) == Some(true) {
        return vec![Found {
            synced: false,
            offset: 0.,
            lines: vec![Line { start: None, text: "♪ Instrumental ♪".into(), words: vec![] }],
            exact: false,
        }];
    }
    let mut out = Vec::new();
    if let Some(s) = v.get("syncedLyrics").and_then(Value::as_str) {
        let (synced, offset, lines) = parse_lrc(s);
        let exact = lines.iter().any(|l| !l.words.is_empty());
        out.push(Found { synced, offset, lines, exact });
    }
    if let Some(p) = v.get("plainLyrics").and_then(Value::as_str) {
        out.push(Found {
            synced: false,
            offset: 0.,
            lines: p.lines().map(|t| Line { start: None, text: t.into(), words: vec![] }).collect(),
            exact: false,
        });
    }
    out
}

fn from_lrclib(song: &Song) -> Vec<Found> {
    let artist = clean(song.artist_name());
    let title = clean(&song.title);
    if artist.is_empty() || title.is_empty() {
        return vec![];
    }
    let Ok(http) = reqwest::blocking::Client::builder().timeout(Duration::from_secs(10)).user_agent("Resonance v0.1.0").build() else {
        return vec![];
    };
    let get = |url: String| -> Option<Value> {
        let res = http.get(url).header("Lrclib-Client", "Resonance v0.1.0").send().ok()?;
        if !res.status().is_success() {
            return None;
        }
        res.json().ok()
    };
    // exact match first (duration picks the right version)
    let mut q = format!("artist_name={}&track_name={}", urlencoding::encode(&artist), urlencoding::encode(&title));
    if let Some(a) = &song.album {
        q.push_str(&format!("&album_name={}", urlencoding::encode(&clean(a))));
    }
    if let Some(d) = song.duration {
        q.push_str(&format!("&duration={d}"));
    }
    if let Some(v) = get(format!("https://lrclib.net/api/get?{q}")) {
        let found = lrclib_records(&v);
        if !found.is_empty() {
            return found;
        }
    }
    // fuzzy search, preferring synced results with a close duration
    let Some(Value::Array(list)) =
        get(format!("https://lrclib.net/api/search?track_name={}&artist_name={}", urlencoding::encode(&title), urlencoding::encode(&artist)))
    else {
        return vec![];
    };
    let dur = song.duration.unwrap_or(0) as f64;
    let close: Vec<&Value> =
        list.iter().filter(|r| dur == 0. || r.get("duration").and_then(Value::as_f64).is_none_or(|d| (d - dur).abs() <= 3.)).collect();
    let best = close
        .iter()
        .find(|r| r.get("syncedLyrics").is_some_and(|s| s.is_string()))
        .or_else(|| close.iter().find(|r| r.get("plainLyrics").is_some_and(|s| s.is_string()) || r.get("instrumental") == Some(&Value::Bool(true))));
    best.map(|r| lrclib_records(r)).unwrap_or_default()
}

/// Best lyrics for a song, or None. Blocking: call from the background executor.
pub fn resolve(c: &Client, song: &Song, online: bool, words: crate::config::WordSync) -> Option<Lyrics> {
    use crate::config::WordSync;
    let finish = |#[allow(unused_mut)] mut f: Found, source| {
        // debug: drop word timing to exercise the estimate (RESONANCE_LINES_ONLY=1)
        #[cfg(debug_assertions)]
        if std::env::var_os("RESONANCE_LINES_ONLY").is_some() {
            f.lines.iter_mut().for_each(|l| l.words.clear());
            f.exact = false;
        }
        let mut lines = f.lines;
        if f.synced {
            match words {
                WordSync::Auto => estimate_words(&mut lines),
                WordSync::Exact => {}
                WordSync::Off => lines.iter_mut().for_each(|l| l.words.clear()),
            }
        }
        Lyrics { synced: f.synced, offset: f.offset, lines, source, exact_words: f.exact, audio_words: false }
    };
    let server: Vec<Found> = from_server(c, song).into_iter().filter(has_content).collect();
    if let Some(i) = server.iter().position(|f| f.synced) {
        return Some(finish(server.into_iter().nth(i).unwrap(), Source::Server));
    }
    let remote: Vec<Found> = if online { from_lrclib(song).into_iter().filter(has_content).collect() } else { vec![] };
    if let Some(i) = remote.iter().position(|f| f.synced) {
        return Some(finish(remote.into_iter().nth(i).unwrap(), Source::Lrclib));
    }
    if let Some(f) = server.into_iter().next() {
        return Some(finish(f, Source::Server));
    }
    remote.into_iter().next().map(|f| finish(f, Source::Lrclib))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_enhanced_lrc() {
        let (synced, _, lines) = parse_lrc("[00:12.00]<00:12.00>Hold <00:12.40>the <00:12.70>lantern<00:13.50>\n[00:15.00]Next line");
        assert!(synced);
        assert_eq!(lines[0].text, "Hold the lantern");
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].words[2].end, 13500.);
        assert_eq!(lines[0].words[0].end, 12400.);
        assert!(lines[1].words.is_empty());
    }

    #[test]
    fn repeated_timestamps_and_estimates() {
        let (synced, _, mut lines) = parse_lrc("[00:01.00][00:20.00]Chorus line here\n[00:05.00]Verse");
        assert!(synced);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2].start, Some(20000.));
        estimate_words(&mut lines);
        assert_eq!(lines[0].words.len(), 3);
        assert!(lines[0].words[2].end <= 5000.);
    }

    #[test]
    fn counts_syllables() {
        for (w, n) in [("the", 1.), ("time", 1.), ("little", 2.), ("every", 3.), ("through", 1.), ("hjemmefra,", 3.), ("愛してる", 4.), ("—", 0.)]
        {
            assert_eq!(syllables(w), n, "{w}");
        }
        assert_eq!(tokens("Hold the  lantern "), vec!["Hold ", "the  ", "lantern "]);
    }

    #[test]
    fn plain_text() {
        let (synced, _, lines) = parse_lrc("just\nwords");
        assert!(!synced);
        assert_eq!(lines.len(), 2);
    }
}
