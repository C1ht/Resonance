//! Word timing from the audio, for lyrics that only have line timestamps.
//!
//! The song is decoded once and reduced to two curves at 10 ms steps:
//! - **activity**: how much centred, harmonic sound there is in the voice band
//!   (vocals are usually mixed to the centre; drums are filtered out by
//!   separating harmonic from percussive sound), relative to the music around it
//! - **onsets**: where new harmonic sound starts in that band, which is where
//!   sung syllables begin
//!
//! Each line is then aligned: it ends where the singing stops (not when the
//! next line starts), and its words are placed on the onsets that best fit
//! durations proportional to their syllables. With no clear onsets the
//! syllable proportions win, so a bad guess is no worse than the plain estimate.

use std::sync::{Arc, Mutex};

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::lyrics::{Line, Lyrics, word_weight};

/// Frame step of the curves, ms.
pub const HOP_MS: f64 = 10.;

pub struct Envelope {
    /// vocal activity per frame, 0..1
    pub act: Vec<f32>,
    /// onset strength per frame, about 1 for a clear onset
    pub onset: Vec<f32>,
}

/// Analyses of the last few songs (about 25 KB per minute each).
static CACHE: Mutex<Vec<(String, Arc<Envelope>)>> = Mutex::new(Vec::new());

/// The analysis of a song, if it has been done.
pub fn cached(id: &str) -> Option<Arc<Envelope>> {
    CACHE.lock().ok()?.iter().find(|(i, _)| i == id).map(|(_, e)| e.clone())
}

/// Decodes and analyses a song's file, and keeps the result. Blocking (about
/// half a second for a typical song): call it on a background thread.
pub fn analyse_file(id: &str, bytes: Vec<u8>) -> Option<Arc<Envelope>> {
    let (rate, mid, side) = crate::audio::decode_mid_side(bytes)?;
    let env = Arc::new(analyse(rate, mid, side)?);
    if let Ok(mut c) = CACHE.lock() {
        c.retain(|(i, _)| i != id);
        c.push((id.to_string(), env.clone()));
        let extra = c.len().saturating_sub(8);
        c.drain(..extra);
    }
    Some(env)
}

/// A copy of a song just for analysis, when the player's own stream isn't kept
/// (transcoded streams have no known length): a small Opus transcode (the
/// voice band is all that matters), else the original file. Blocking.
pub fn fetch_copy(c: &crate::api::Client, id: &str) -> Option<Vec<u8>> {
    let http = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(120)).build().ok()?;
    [c.stream_url_with(id, 96, "opus"), c.download_url(id)].into_iter().find_map(|url| {
        let res = http.get(url).send().ok()?;
        let audio = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|t| !t.contains("json") && !t.contains("xml") && !t.starts_with("text/"));
        if !res.status().is_success() || !audio {
            return None;
        }
        let b = res.bytes().ok()?;
        (b.len() > 1024 && b.len() < 400 << 20).then(|| b.to_vec())
    })
}

/// Lyrics with estimated word timing, re-timed to the audio.
pub fn refine(lyrics: &Lyrics, env: &Envelope) -> Lyrics {
    let mut out = lyrics.clone();
    env.align(&mut out.lines, out.offset);
    out.audio_words = true;
    out
}

fn percentile(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.;
    }
    let k = ((v.len() - 1) as f32 * q).round() as usize;
    *v.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1
}

/// Median of `x` around each point along one axis: `len` points `stride` apart,
/// starting at `base`, over ±`r` points.
fn median_line(x: &[f32], base: usize, stride: usize, len: usize, r: usize, out: &mut [f32], win: &mut Vec<f32>) {
    for i in 0..len {
        let (a, b) = (i.saturating_sub(r), (i + r + 1).min(len));
        win.clear();
        win.extend((a..b).map(|j| x[base + j * stride]));
        let k = win.len() / 2;
        out[base + i * stride] = *win.select_nth_unstable_by(k, |p, q| p.total_cmp(q)).1;
    }
}

/// Analyses decoded audio (see [`crate::audio::decode_mid_side`]).
pub fn analyse(rate: u32, mid: Vec<f32>, side: Vec<f32>) -> Option<Envelope> {
    // high sample rates: halve until near 44.1/48 kHz (the voice band is far below)
    let (mut rate, mut mid, mut side) = (rate, mid, side);
    while rate > 60_000 {
        mid = mid.chunks_exact(2).map(|c| (c[0] + c[1]) * 0.5).collect();
        side = side.chunks_exact(2).map(|c| (c[0] + c[1]) * 0.5).collect();
        rate /= 2;
    }
    let n = if rate > 32_000 { 2048 } else { 1024 };
    let hop = (rate as f64 * HOP_MS / 1000.).round() as usize;
    if mid.len() < n * 2 || hop == 0 {
        return None;
    }
    let frames = (mid.len() - n) / hop + 1;
    let bin_hz = rate as f32 / n as f32;
    let lo = (150. / bin_hz).ceil() as usize;
    let hi = ((5000. / bin_hz) as usize).min(n / 2 - 1); // low sample rates stop at Nyquist
    if hi <= lo + 16 {
        return None;
    }
    let nb = hi - lo;
    let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();
    let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
    let mut buf = vec![Complex::new(0f32, 0f32); n];
    let mut scratch = vec![Complex::new(0f32, 0f32); fft.get_inplace_scratch_len()];

    // centre spectrogram: mid magnitude, kept where mid outweighs side
    let mut x = vec![0f32; frames * nb];
    for t in 0..frames {
        let o = t * hop;
        for i in 0..n {
            buf[i] = Complex::new(mid[o + i] * window[i], side[o + i] * window[i]);
        }
        fft.process_with_scratch(&mut buf, &mut scratch);
        // one complex FFT carries both real signals: M = (Z[k] + conj Z[n-k]) / 2, S = (Z[k] - conj Z[n-k]) / 2i
        for b in 0..nb {
            let k = lo + b;
            let (z, zc) = (buf[k], buf[n - k].conj());
            let m = (z + zc) * 0.5;
            let s = (z - zc) * Complex::new(0., -0.5);
            let (pm, ps) = (m.norm_sqr(), s.norm_sqr());
            let c = ((pm - ps) / (pm + ps + 1e-20)).max(0.);
            x[t * nb + b] = (pm * c).sqrt();
        }
    }
    drop((mid, side));
    if std::env::var_os("RESONANCE_NO_REPET").is_none() {
        remove_repeating(&mut x, frames, nb);
    }

    // harmonic/percussive separation: sustained tones are smooth across time,
    // hits are smooth across frequency
    let mut h = vec![0f32; x.len()];
    let mut p = vec![0f32; x.len()];
    let mut win = Vec::with_capacity(32);
    for b in 0..nb {
        median_line(&x, b, nb, frames, 8, &mut h, &mut win);
    }
    for t in 0..frames {
        median_line(&x, t * nb, 1, nb, 8, &mut p, &mut win);
    }
    for i in 0..x.len() {
        let (hh, pp) = (h[i] * h[i], p[i] * p[i]);
        x[i] *= hh / (hh + pp + 1e-20);
    }
    drop((h, p));

    // activity: voice-band energy in dB against the music around it
    let (v0, v1) = (((250. / bin_hz) as usize).saturating_sub(lo), ((3500. / bin_hz) as usize).saturating_sub(lo).min(nb));
    let energy: Vec<f32> = (0..frames).map(|t| x[t * nb + v0..t * nb + v1].iter().map(|a| a * a).sum()).collect();
    let peak = energy.iter().copied().fold(0f32, f32::max);
    if peak <= 0. {
        return None;
    }
    let db: Vec<f32> = energy.iter().map(|e| 10. * (e / peak + 1e-7).log10()).collect();
    let global_hi = percentile(&mut db.clone(), 0.9);
    let span = 400; // ±4 s
    let stride = 25;
    let mut marks = Vec::new();
    let mut tmp = Vec::with_capacity(2 * span + 1);
    for c in (0..frames).step_by(stride).chain(std::iter::once(frames - 1)) {
        tmp.clear();
        tmp.extend_from_slice(&db[c.saturating_sub(span)..(c + span + 1).min(frames)]);
        let floor = percentile(&mut tmp, 0.1);
        let ceil = percentile(&mut tmp, 0.95).max(global_hi - 6.);
        marks.push((c, floor, ceil));
    }
    let mut act = vec![0f32; frames];
    for w in marks.windows(2) {
        let ((c0, f0, h0), (c1, f1, h1)) = (w[0], w[1]);
        for t in c0..=c1 {
            let a = if c1 > c0 { (t - c0) as f32 / (c1 - c0) as f32 } else { 0. };
            let (floor, ceil) = (f0 + (f1 - f0) * a, h0 + (h1 - h0) * a);
            act[t] = ((db[t] - floor) / (ceil - floor).max(6.)).clamp(0., 1.);
        }
    }

    // onsets: rise in log magnitude per bin, against the previous frame's
    // neighbouring bins (so vibrato doesn't count), 200 Hz to 4 kHz
    let (o0, o1) = (((200. / bin_hz) as usize).saturating_sub(lo), ((4000. / bin_hz) as usize).saturating_sub(lo).min(nb));
    let scale = {
        let mut v: Vec<f32> = x.iter().copied().filter(|a| *a > 0.).collect();
        percentile(&mut v, 0.9).max(1e-12)
    };
    let lc: Vec<f32> = x.iter().map(|a| (1. + 20. * a / scale).ln()).collect();
    drop(x);
    let mut flux = vec![0f32; frames];
    for t in 1..frames {
        let (cur, prev) = (&lc[t * nb..(t + 1) * nb], &lc[(t - 1) * nb..t * nb]);
        flux[t] = (o0..o1)
            .map(|b| {
                let pm = prev[b.saturating_sub(1)].max(prev[b]).max(prev[(b + 1).min(nb - 1)]);
                (cur[b] - pm).max(0.)
            })
            .sum();
    }
    // above the local average, scaled by the song's strong onsets
    let mut onset = vec![0f32; frames];
    let r = 50;
    let mut sum: f32 = flux[..r.min(frames)].iter().sum();
    let mut count = r.min(frames);
    for t in 0..frames {
        if t + r < frames {
            sum += flux[t + r];
            count += 1;
        }
        if t > r {
            sum -= flux[t - r - 1];
            count -= 1;
        }
        onset[t] = (flux[t] - sum / count as f32).max(0.);
    }
    let strong = percentile(&mut onset.iter().copied().filter(|v| *v > 0.).collect::<Vec<_>>(), 0.98).max(1e-9);
    // a little tolerance in time: each frame takes the best of ±2
    let raw: Vec<f32> = onset.iter().map(|v| (v / strong).min(1.5)).collect();
    for t in 0..frames {
        onset[t] = raw[t.saturating_sub(2)..(t + 3).min(frames)].iter().copied().fold(0., f32::max);
    }
    Some(Envelope { act, onset })
}

/// The backing of most songs repeats bar after bar while the voice doesn't
/// (REPET, Rafii & Pardo): find the repeating period, model the background as
/// the median of the same moment a few periods before and after, and keep
/// what rises above it.
fn remove_repeating(x: &mut [f32], frames: usize, nb: usize) {
    // coarse bands, log-compressed, mean removed
    const BANDS: usize = 32;
    let per = nb.div_ceil(BANDS);
    let mut c = vec![0f32; frames * BANDS];
    for t in 0..frames {
        for b in 0..nb {
            c[t * BANDS + b / per] += x[t * nb + b];
        }
    }
    let scale = c.iter().sum::<f32>() / c.len() as f32 + 1e-12;
    c.iter_mut().for_each(|v| *v = (1. + *v / scale).ln());
    for b in 0..BANDS {
        let m = (0..frames).map(|t| c[t * BANDS + b]).sum::<f32>() / frames as f32;
        (0..frames).for_each(|t| c[t * BANDS + b] -= m);
    }
    // beat spectrum: self-similarity at each lag
    let max_lag = 450.min(frames / 4);
    if max_lag < 160 {
        return;
    }
    let ac: Vec<f32> = (0..=max_lag + 1)
        .map(|l| {
            let n = frames - l;
            (0..n)
                .map(|t| c[t * BANDS..(t + 1) * BANDS].iter().zip(&c[(t + l) * BANDS..(t + l + 1) * BANDS]).map(|(a, b)| a * b).sum::<f32>())
                .sum::<f32>()
                / n as f32
        })
        .collect();
    // the period: the strongest repetition from 1.5 s to 4.5 s (a bar or two), to a fraction of a frame
    let l = (150..=max_lag).max_by(|&a, &b| ac[a].total_cmp(&ac[b])).unwrap_or(200);
    let (y0, y1, y2) = (ac[l - 1], ac[l], ac[l + 1]);
    let den = y0 - 2. * y1 + y2;
    let period = l as f32 + if den.abs() > 1e-12 { (0.5 * (y0 - y2) / den).clamp(-0.5, 0.5) } else { 0. };
    if ac[l] <= 0.05 * ac[0] {
        return; // nothing repeats
    }
    let orig = x.to_vec();
    let mut bg = vec![0f32; nb];
    let mut win = Vec::with_capacity(8);
    for t in 0..frames {
        let at: Vec<usize> =
            (-3i32..=3).filter_map(|m| usize::try_from(t as i64 + (m as f32 * period).round() as i64).ok()).filter(|&u| u < frames).collect();
        if at.len() < 3 {
            continue;
        }
        for b in 0..nb {
            win.clear();
            win.extend(at.iter().map(|&u| orig[u * nb + b]));
            let k = win.len() / 2;
            bg[b] = *win.select_nth_unstable_by(k, |p, q| p.total_cmp(q)).1;
        }
        for b in 0..nb {
            let v = &mut x[t * nb + b];
            *v = (*v - bg[b]).max(0.);
        }
    }
}

/// How strongly the durations should stick to the syllable proportions,
/// against landing on onsets.
const PRIOR: f32 = 0.8;

impl Envelope {
    fn frame(&self, ms: f64) -> usize {
        ((ms / HOP_MS).round().max(0.) as usize).min(self.act.len().saturating_sub(1))
    }

    /// Re-times the words of every line (texts unchanged). `offset` is the
    /// lyrics offset (lyric time = audio time + offset).
    pub fn align(&self, lines: &mut [Line], offset: f64) {
        if self.act.len() < 10 {
            return;
        }
        // only sustained sound: an opening (min then max over ±30 ms) drops the
        // short blips the backing leaves behind, which sung syllables outlast
        let n = self.act.len();
        let r = 3;
        let eroded: Vec<f32> = (0..n).map(|t| self.act[t.saturating_sub(r)..(t + r + 1).min(n)].iter().copied().fold(1., f32::min)).collect();
        let act: Vec<f32> = (0..n).map(|t| eroded[t.saturating_sub(r)..(t + r + 1).min(n)].iter().copied().fold(0., f32::max)).collect();
        let starts: Vec<Option<f64>> = lines.iter().map(|l| l.start).collect();
        for (i, line) in lines.iter_mut().enumerate() {
            let Some(s) = line.start else { continue };
            if line.words.is_empty() {
                continue;
            }
            let next = starts[i + 1..].iter().flatten().copied().find(|n| *n > s);
            if let Some(times) = self.align_line(&act, line, s - offset, next.map(|n| n - offset)) {
                for (w, (a, b)) in line.words.iter_mut().zip(times) {
                    w.start = a + offset;
                    w.end = b + offset;
                }
            }
        }
    }

    /// Start and end (audio ms) of each word of one line.
    fn align_line(&self, act: &[f32], line: &Line, s: f64, next: Option<f64>) -> Option<Vec<(f64, f64)>> {
        let k = line.words.len();
        let n = line.words.len();
        let weights: Vec<f32> = line.words.iter().enumerate().map(|(j, w)| word_weight(&w.text, j + 1 == n)).collect();
        let syl: f32 = line.words.iter().map(|w| crate::lyrics::syllables(&w.text)).sum();
        let last = self.act.len() - 1;

        // the singing may start a touch off the timestamp: where the voice comes
        // in after a pause nearby, else a clear onset nearby
        let a0 = self.frame(s);
        // what counts as singing here: well above the quiet around this line, towards its voice
        let reach = self.frame(next.unwrap_or(s + syl as f64 * 650. + 900.).min(s + syl as f64 * 650. + 900.));
        let th = {
            let mut inside = act[a0..=reach.max(a0)].to_vec();
            let mut around = act[self.frame(s - 1000.)..=(reach + 50).min(last)].to_vec();
            let (hi, lo) = (percentile(&mut inside, 0.8), percentile(&mut around, 0.1));
            (lo + 0.65 * (hi - lo)).clamp(0.35, 0.8)
        };
        let (w0, w1) = (self.frame(s - 200.), self.frame(s + 250.).min(last));
        let rise = (w0.max(10)..=w1)
            .filter(|&f| act[f] >= th && act[f - 1] < th && act[f - 10..f].iter().all(|v| *v < th))
            .min_by_key(|&f| f.abs_diff(a0))
            .map(|f| (f.saturating_sub(8)..=(f + 3).min(last)).max_by(|&a, &b| self.onset[a].total_cmp(&self.onset[b])).unwrap_or(f));
        let start = rise.unwrap_or_else(|| {
            (self.frame(s - 150.)..=self.frame(s + 250.).min(last))
                .map(|f| (f, self.onset[f] - 0.4 * (f as f32 - a0 as f32).abs() / 25.))
                .filter(|(_, v)| *v > 0.45)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(a0, |(f, _)| f)
        });
        if start >= last {
            return None;
        }

        // it ends where the singing stops, between a short and a long reading of the line
        let cap = next.map_or(f64::MAX, |nx| nx - 40.).min(start as f64 * HOP_MS + syl as f64 * 650. + 900.);
        let hi = self.frame(cap).max(start + 1);
        let lo = (start + ((syl * 110.).max(300.) / HOP_MS as f32) as usize).min(hi);
        // the end that takes in the most singing for the least quiet: a short
        // pause inside the line is bridged, a blip of backing (or the next line
        // coming in early) after a long quiet isn't
        let mut run = 0f32;
        let mut best = (0f32, None);
        for f in start..=hi {
            run += if act[f] >= th { 1. } else { -0.6 };
            if run > best.0 {
                best = (run, Some(f));
            }
        }
        let end = match best.1 {
            Some(f) => (f + 3).clamp(lo, hi),
            None => self.frame((start as f64 * HOP_MS + syl as f64 * 230. + 400.).min(cap)).clamp(lo, hi),
        };
        let total = end - start;
        if total < 2 {
            return None;
        }

        // word starts: best mix of onsets and syllable-proportional durations
        let wsum: f32 = weights.iter().sum();
        let expect: Vec<f32> = weights.iter().map(|w| total as f32 * w / wsum).collect();
        let bounds = if k == 1 {
            vec![]
        } else {
            let cost = |d: usize, e: f32| {
                let r = (d as f32 / e.max(1.)).ln();
                PRIOR * r * r
            };
            let range = |e: f32| ((e * 0.4).max(4.) as usize, (e * 2.6).max(8.) as usize);
            const NEG: f32 = f32::NEG_INFINITY;
            // score[j][t]: word j+1 starts at frame start+t
            let mut score = vec![vec![NEG; total + 1]; k];
            let mut from = vec![vec![0usize; total + 1]; k];
            score[0][0] = 0.;
            for j in 1..k {
                let (dmin, dmax) = range(expect[j - 1]);
                for t in 1..total {
                    let mut best = (NEG, 0);
                    for d in dmin..=dmax.min(t) {
                        let prev = score[j - 1][t - d];
                        if prev == NEG {
                            continue;
                        }
                        let v = prev - cost(d, expect[j - 1]);
                        if v > best.0 {
                            best = (v, t - d);
                        }
                    }
                    if best.0 > NEG {
                        // an onset only counts if singing follows it
                        let after = act[start + t..(start + t + 8).min(last)].iter().sum::<f32>() / 8.;
                        score[j][t] = best.0 + self.onset[start + t] * (after / th).min(1.);
                        from[j][t] = best.1;
                    }
                }
            }
            let (dmin, dmax) = range(expect[k - 1]);
            let tail = (1..total)
                .filter(|&t| score[k - 1][t] > NEG && (dmin..=dmax).contains(&(total - t)))
                .map(|t| (t, score[k - 1][t] - cost(total - t, expect[k - 1])))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let Some((mut t, _)) = tail else { return None };
            let mut out = vec![0; k - 1];
            for j in (1..k).rev() {
                out[j - 1] = t;
                t = from[j][t];
            }
            out
        };

        let mut at: Vec<usize> = std::iter::once(0).chain(bounds).map(|t| start + t).collect();
        at.push(end);
        let ms = |f: usize| f as f64 * HOP_MS;
        Some(
            (0..k)
                .map(|j| {
                    let (a, b) = (at[j], at[j + 1]);
                    // a pause before the next word: this one ends where the voice stops
                    let mut stop = b;
                    if j + 1 < k {
                        let mid = a + (b - a) / 2;
                        if let Some(f) = (mid..b).find(|&f| (f..b.saturating_sub(3)).all(|g| act[g] < th * 0.75)) {
                            if b - f >= 15 {
                                stop = f;
                            }
                        }
                    }
                    (ms(a), ms(stop.max(a + 1)))
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{Line, Word, estimate_words};

    /// The previous estimate (characters, filling the gap), for comparison.
    fn old_estimate(lines: &mut [Line]) {
        let starts: Vec<Option<f64>> = lines.iter().map(|l| l.start).collect();
        for (i, l) in lines.iter_mut().enumerate() {
            let start = l.start.unwrap();
            let toks: Vec<String> = l.text.split_inclusive(' ').map(String::from).collect();
            let next = starts[i + 1..].iter().flatten().next().copied();
            let chars = l.text.chars().filter(|c| !c.is_whitespace()).count() as f64;
            let natural = 350. + chars * 75.;
            let span = next.map(|n| n - start - 120.).unwrap_or(natural).min(natural * 1.4).max(400.);
            let weights: Vec<f64> = toks.iter().map(|t| t.trim().chars().count() as f64 + 1.5).collect();
            let total: f64 = weights.iter().sum();
            let mut t = start;
            l.words = toks
                .into_iter()
                .zip(weights)
                .map(|(text, w)| {
                    let d = span * w / total;
                    t += d;
                    Word { start: t - d, end: t, text }
                })
                .collect();
        }
    }

    /// Word-start error against generated tracks with known timing:
    /// RESONANCE_VOCAL_EVAL=<dir with name.wav + name.json> cargo test eval -- --nocapture
    #[test]
    fn eval() {
        let Some(dir) = std::env::var_os("RESONANCE_VOCAL_EVAL") else { return };
        let mut files: Vec<_> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
        files.sort();
        for wav in files {
            let truth: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(wav.with_extension("json")).unwrap()).unwrap();
            let truth: Vec<(f64, Vec<(String, f64, f64)>)> = truth
                .as_array()
                .unwrap()
                .iter()
                .map(|l| {
                    let ws = l["words"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|w| (w["text"].as_str().unwrap().to_string(), w["start"].as_f64().unwrap(), w["end"].as_f64().unwrap()))
                        .collect();
                    (l["start"].as_f64().unwrap(), ws)
                })
                .collect();
            let mut lines: Vec<Line> = truth
                .iter()
                .map(|(s, ws)| Line { start: Some(*s), text: ws.iter().map(|w| w.0.as_str()).collect::<String>(), words: vec![] })
                .collect();
            let mut old = lines.clone();
            old_estimate(&mut old);
            estimate_words(&mut lines);
            let report = |name: &str, lines: &[Line]| {
                let mut errs = vec![];
                let mut end_errs = vec![];
                for (l, (_, ws)) in lines.iter().zip(&truth) {
                    for (w, t) in l.words.iter().zip(ws) {
                        errs.push((w.start - t.1).abs());
                    }
                    if let (Some(w), Some(t)) = (l.words.last(), ws.last()) {
                        end_errs.push((w.end - t.2).abs());
                    }
                }
                let n = errs.len() as f64;
                let mean = errs.iter().sum::<f64>() / n;
                let within = |ms: f64| errs.iter().filter(|e| **e <= ms).count() as f64 / n * 100.;
                let end = end_errs.iter().sum::<f64>() / end_errs.len() as f64;
                println!(
                    "{name:>10}: start err mean {mean:5.0} ms, ≤100 {:3.0}%, ≤200 {:3.0}%, line-end err {end:5.0} ms",
                    within(100.),
                    within(200.)
                );
            };
            println!("{}", wav.file_name().unwrap().to_string_lossy());
            report("old", &old);
            report("estimate", &lines);
            let t0 = std::time::Instant::now();
            let (rate, mid, side) = crate::audio::decode_mid_side(std::fs::read(&wav).unwrap()).unwrap();
            let env = analyse(rate, mid, side).unwrap();
            let took = t0.elapsed();
            env.align(&mut lines, 0.);
            report("audio", &lines);
            println!("{:>10}  analysis {:.2}s", "", took.as_secs_f32());
            if std::env::var_os("RESONANCE_VOCAL_DUMP").is_some() {
                let out: Vec<String> = env.act.iter().zip(&env.onset).map(|(a, o)| format!("{a:.3} {o:.3}")).collect();
                std::fs::write(wav.with_extension("env.txt"), out.join("\n")).unwrap();
                let words: Vec<String> =
                    lines.iter().flat_map(|l| l.words.iter().map(|w| format!("{:.0} {:.0} {}", w.start, w.end, w.text.trim()))).collect();
                std::fs::write(wav.with_extension("aligned.txt"), words.join("\n")).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod song_check {
    /// RESONANCE_VOCAL_SONG=<audio> RESONANCE_VOCAL_LRC=<lrclib json> cargo test song -- --nocapture
    #[test]
    fn song() {
        let (Some(song), Some(lrc)) = (std::env::var_os("RESONANCE_VOCAL_SONG"), std::env::var_os("RESONANCE_VOCAL_LRC")) else { return };
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(lrc).unwrap()).unwrap();
        let (_, offset, mut lines) = crate::lyrics::parse_lrc(v["syncedLyrics"].as_str().unwrap());
        crate::lyrics::estimate_words(&mut lines);
        let est = lines.clone();
        let (rate, mid, side) = crate::audio::decode_mid_side(std::fs::read(song).unwrap()).unwrap();
        let env = super::analyse(rate, mid, side).unwrap();
        env.align(&mut lines, offset);
        for (a, e) in lines.iter().zip(&est).take(40) {
            if a.words.is_empty() {
                continue;
            }
            let span = |l: &crate::lyrics::Line| format!("{:6.0}-{:6.0}", l.words[0].start, l.words.last().unwrap().end);
            println!(
                "{} est {}  audio {}  | {}",
                a.start.unwrap(),
                span(e),
                span(a),
                a.words.iter().map(|w| format!("{}@{:.0}", w.text.trim(), w.start - a.start.unwrap())).collect::<Vec<_>>().join(" ")
            );
        }
    }
}
