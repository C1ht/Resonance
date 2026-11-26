//! The lossless / lossy badge: a wave icon (smooth = lossless, flattened =
//! lossy), optionally with the quality name, opening a card with codec, bit
//! depth, sample rate and bitrate. For the playing song it describes what the
//! server actually delivered (so a transcode shows as such).

use gpui::{AnyElement, App, ElementId, IntoElement, ParentElement, Styled, div, prelude::*, px};

use crate::api::Song;
use crate::audio::StreamFormat;
use crate::state;
use crate::theme::{Theme, theme};
use crate::ui::kit::icon;

#[derive(Clone, Debug, PartialEq)]
pub struct BadgeData {
    /// codec, e.g. "FLAC"
    pub label: String,
    pub lossless: bool,
    /// "Lossless", "Hi-Res lossless", "Lossy", "Mixed"
    pub kind: String,
    /// first line of the card
    pub title: String,
    pub lines: Vec<String>,
}

const LOSSLESS: [&str; 10] = ["flac", "alac", "wav", "aiff", "aif", "ape", "wv", "dsf", "dff", "tta"];
const LOSSLESS_CODECS: [&str; 9] = ["flac", "alac", "wavpack", "wv", "ape", "tta", "wav", "aiff", "aif"];

#[derive(Clone, Copy, PartialEq)]
enum Tier {
    HiRes,
    Lossless,
    Lossy,
}

fn tier(suffix: Option<&str>, depth: Option<u32>, rate: Option<u32>) -> Tier {
    match suffix {
        Some(s) if LOSSLESS.contains(&s.to_lowercase().as_str()) => {
            if depth.unwrap_or(0) > 16 || rate.unwrap_or(0) > 48000 {
                Tier::HiRes
            } else {
                Tier::Lossless
            }
        }
        _ => Tier::Lossy,
    }
}

fn tier_label(t: Tier) -> &'static str {
    match t {
        Tier::HiRes => "Hi-Res lossless",
        Tier::Lossless => "Lossless",
        Tier::Lossy => "Lossy",
    }
}

fn khz(rate: Option<u32>) -> Option<String> {
    rate.map(|r| {
        let k = r as f64 / 1000.;
        if k.fract() == 0. { format!("{k} kHz") } else { format!("{k:.1} kHz") }
    })
}

fn kbps(n: Option<f64>, exact: bool) -> Option<String> {
    n.filter(|n| *n > 0.).map(|n| format!("{}{} kbps", if exact { "" } else { "~" }, n.round() as u64))
}

fn join(parts: Vec<Option<String>>) -> String {
    parts.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn is_lossless_codec(c: &str) -> bool {
    let c = c.to_lowercase();
    LOSSLESS_CODECS.contains(&c.as_str()) || c.starts_with("pcm")
}

/// Display name for a delivered codec ("pcm_s16le" from a WAV → "WAV").
fn codec_label(codec: &str, mime: Option<&str>, suffix: Option<&str>) -> String {
    let c = codec.to_lowercase();
    if c.starts_with("pcm") {
        return if mime.unwrap_or("").contains("aif") || suffix.unwrap_or("").contains("aif") { "AIFF".into() } else { "WAV".into() };
    }
    match c.as_str() {
        "vorbis" => "Vorbis".into(),
        "ogg" => "OGG".into(),
        _ => c.to_uppercase(),
    }
}

/// Badge for the playing song, built from what was actually delivered.
pub fn song_badge(song: &Song, stream: Option<&StreamFormat>) -> BadgeData {
    let local = crate::offline::is_downloaded(&song.id);
    let src = song.suffix.as_deref().unwrap_or("?").to_uppercase();
    let file_line = || {
        join(vec![
            Some(src.clone()),
            song.bit_depth.map(|d| format!("{d}-bit")),
            khz(song.sampling_rate),
            kbps(song.bit_rate.map(|b| b as f64), true),
        ])
    };
    let Some(stream) = stream else {
        // not measured yet: describe the file itself
        let t = tier(song.suffix.as_deref(), song.bit_depth, song.sampling_rate);
        return BadgeData {
            label: src.clone(),
            lossless: t != Tier::Lossy,
            kind: tier_label(t).into(),
            title: "Checking stream…".into(),
            lines: vec![file_line()],
        };
    };
    let label = codec_label(&stream.codec, stream.mime.as_deref(), song.suffix.as_deref());
    let suffix = song.suffix.as_deref().unwrap_or("").to_lowercase();
    let codec = stream.codec.to_lowercase();
    let same_codec = codec == suffix
        || (is_lossless_codec(&codec) && !suffix.is_empty() && is_lossless_codec(&suffix) && label == codec_label(&suffix, None, Some(&suffix)))
        || (codec == "aac" && ["m4a", "mp4", "aac"].iter().any(|x| suffix.contains(x)));
    // a lossy file re-encoded to the same codec at a much lower rate is still a transcode
    let reencoded = same_codec && !is_lossless_codec(&codec) && matches!((stream.bitrate, song.bit_rate), (Some(s), Some(o)) if s < o as f64 * 0.85);
    let transcoded = !local && (!same_codec || reencoded);
    let lossless = is_lossless_codec(&codec);
    let hires = lossless && (stream.bit_depth.unwrap_or(0) > 16 || stream.sample_rate.unwrap_or(0) > 48000);
    let channels = match stream.channels {
        Some(1) => Some("Mono".to_string()),
        Some(2) => Some("Stereo".to_string()),
        Some(n) => Some(format!("{n} channels")),
        None => None,
    };
    let kind = if hires {
        "Hi-Res lossless"
    } else if lossless {
        "Lossless"
    } else {
        "Lossy"
    };
    let mut lines = vec![join(vec![
        (!transcoded).then(|| label.clone()),
        stream.bit_depth.filter(|_| lossless).map(|d| format!("{d}-bit")),
        khz(stream.sample_rate),
        kbps(stream.bitrate, stream.exact),
    ])];
    lines.push(if transcoded {
        format!("From {}", file_line())
    } else {
        join(vec![channels, Some(if local { "Downloaded".into() } else { "Original file".into() })])
    });
    lines.retain(|l| !l.is_empty());
    BadgeData {
        label: label.clone(),
        lossless,
        kind: kind.into(),
        title: if transcoded { format!("Transcoded to {label}") } else { kind.into() },
        lines,
    }
}

/// Summary for a whole album / list of songs.
pub fn songs_badge(songs: &[Song]) -> Option<BadgeData> {
    if songs.is_empty() {
        return None;
    }
    let mut formats: Vec<String> = Vec::new();
    for s in songs {
        if let Some(f) = s.suffix.as_ref().map(|x| x.to_uppercase())
            && !formats.contains(&f)
        {
            formats.push(f);
        }
    }
    let range = |vals: Vec<u32>, f: &dyn Fn(u32) -> String| {
        let mut u = vals;
        u.sort_unstable();
        u.dedup();
        match (u.first(), u.last()) {
            (Some(a), Some(b)) if a == b => Some(f(*a)),
            (Some(a), Some(b)) => Some(format!("{}–{}", f(*a), f(*b))),
            _ => None,
        }
    };
    let depths: Vec<u32> = songs.iter().filter_map(|s| s.bit_depth).collect();
    let rates: Vec<u32> = songs.iter().filter_map(|s| s.sampling_rate).collect();
    let total: f64 = songs.iter().map(|s| s.dur()).sum();
    let avg = if total > 0. { (songs.iter().map(|s| s.bit_rate.unwrap_or(0) as f64 * s.dur()).sum::<f64>() / total).round() as u64 } else { 0 };
    let tiers: Vec<Tier> = songs.iter().map(|s| tier(s.suffix.as_deref(), s.bit_depth, s.sampling_rate)).collect();
    let mixed = tiers.iter().any(|t| *t != tiers[0]);
    let all_lossless = tiers.iter().all(|t| *t != Tier::Lossy);
    let kind = if tiers.iter().all(|t| *t == Tier::HiRes) {
        "Hi-Res lossless"
    } else if all_lossless {
        "Lossless"
    } else if tiers.iter().all(|t| *t == Tier::Lossy) {
        "Lossy"
    } else {
        "Mixed"
    };
    let mut lines =
        vec![join(vec![Some(formats.join(" / ")), range(depths, &|v| format!("{v}-bit")), range(rates, &|v| khz(Some(v)).unwrap_or_default())])];
    if avg > 0 {
        lines.push(format!("{avg} kbps average"));
    }
    lines.retain(|l| !l.is_empty());
    Some(BadgeData {
        label: if formats.len() > 2 {
            "Mixed".into()
        } else if formats.is_empty() {
            "?".into()
        } else {
            formats.join(" / ")
        },
        lossless: all_lossless,
        kind: kind.into(),
        title: if mixed { "Mixed quality".into() } else { tier_label(tiers[0]).into() },
        lines,
    })
}

/// The details card.
pub fn card(data: &BadgeData, t: &Theme) -> AnyElement {
    div()
        .min_w(px(200.))
        .max_w(px(380.))
        .py(px(10.))
        .pl(px(12.))
        .pr(px(14.))
        .rounded(px(12.))
        .bg(t.menu_bg)
        .border_1()
        .border_color(t.border_hi)
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(4.))
                .text_size(px(13.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(icon(if data.lossless { "lossless" } else { "lossy" }, 18., t.text_2))
                .child(data.title.clone()),
        )
        .children(
            data.lines
                .iter()
                .map(|l| div().pl(px(26.)).text_size(px(12.5)).line_height(px(19.)).text_color(t.text_2).whitespace_nowrap().child(l.clone())),
        )
        .into_any_element()
}

/// The badge button. `with_label` adds the quality name beside the icon.
pub fn badge(id: impl Into<ElementId>, data: Option<BadgeData>, with_label: bool, cx: &App) -> AnyElement {
    let Some(data) = data else { return div().into_any_element() };
    let t = theme(cx);
    let hover = t.hover;
    let d = data.clone();
    let at = crate::ui::kit::BoundsCell::default();
    div()
        .id(id.into())
        .tooltip(crate::ui::kit::tip("Audio quality", None))
        .relative()
        .child(crate::ui::kit::probe(at.clone()))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.))
        .h(px(32.))
        .when(with_label, |e| e.pl(px(7.)).pr(px(9.)))
        .when(!with_label, |e| e.w(px(32.)).justify_center())
        .rounded_full()
        .cursor_pointer()
        .text_color(t.text_2)
        .hover(move |s| s.bg(hover))
        .on_mouse_down(gpui::MouseButton::Left, move |ev, _, cx| {
            cx.stop_propagation();
            let d = d.clone();
            // directly above the badge, like the speed and volume cards
            let pos = at.get().map(state::PopAt::Above).unwrap_or(state::PopAt::Point(ev.position));
            state::open_popover_at(pos, std::rc::Rc::new(move |t: &Theme, _: &App| card(&d, t)), cx);
        })
        .child(icon(if data.lossless { "lossless" } else { "lossy" }, 20., t.text_2))
        .when(with_label, |e| e.child(div().text_size(px(13.)).font_weight(gpui::FontWeight::MEDIUM).child(data.kind.clone())))
        .into_any_element()
}
