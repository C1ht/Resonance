//! Synced lyrics: follows the song, sweeps word by word, blurs lines by their
//! distance from the one being sung, un-blurs while you scroll around and
//! glides back after a few idle seconds.
//!
//! Like Apple Music, lines don't scroll as one block: when the line changes
//! the view jumps and every line springs into place on its own, the ones
//! further down a moment later, so the text ripples upward. Words rise a
//! touch as they're sung, and long held words glow.
//!
//! GPUI has no blur filter, so blur is drawn as a ring of faint offset copies
//! of the line around a dimmer centre copy. Only lines near the viewport get
//! the copies.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, ElementId, FontWeight, Hsla, IntoElement, ParentElement, Pixels, Point, Render, SharedString,
    Styled, Task, TextAlign, Window, WrappedLine, canvas, div, point, prelude::*, px, relative, size,
};

use crate::config::{self, Settings};
use crate::lyrics::{Lyrics, Source};
use crate::player::PlayerEvent;
use crate::state::{self, Loadable};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, icon, scroll_page_bare};

/// Seconds without scrolling before the view returns to the current line.
const IDLE: f32 = 3.0;
/// Small lead so lines feel on time.
const LEAD_MS: f64 = 250.;
/// Words need far less lead than lines, or the sweep runs ahead of the voice.
const WORD_LEAD_MS: f64 = 60.;
/// Time constant of line transitions (opacity, blur, size), seconds.
const EASE: f32 = 0.16;
/// Line spring: stiffness and damping (just under critical: lines arrive
/// quickly with the faintest overshoot and no long crawl at the end, where
/// whole-pixel text steps would show).
const SPRING_K: f32 = 170.;
const SPRING_C: f32 = 24.;
/// Extra delay per line below the new one before it starts moving, seconds.
const STAGGER: f32 = 0.03;
/// Words held at least this long (ms) glow while sung.
const GLOW_MS: f64 = 900.;

enum Item {
    Line(usize),
    Break { start: f64, end: f64 },
}

pub struct LyricsView {
    song: Option<String>,
    data: Loadable<Option<Arc<Lyrics>>>,
    items: Vec<Item>,
    scroll: SmoothScroll,
    /// Content-relative (top, height) of each item, measured every frame.
    geo: Rc<RefCell<Vec<(f32, f32)>>>,
    placed: bool,
    last_active: Option<usize>,
    browsing: bool,
    idle_task: Option<Task<()>>,
    /// matching estimated word timing to the song's audio
    refine_task: Option<Task<()>>,
    /// animated distance from the active line, per item
    anim: Vec<f32>,
    /// animated hover highlight, per item
    hov: Vec<f32>,
    /// per item: visual offset from its laid-out place (px), its velocity,
    /// and how long until it starts springing back
    lag: Vec<f32>,
    lag_v: Vec<f32>,
    lag_wait: Vec<f32>,
    hovered: Option<usize>,
    /// 1 while following (blurred), 0 while browsing
    focus: f32,
    last_tick: Option<Instant>,
    /// when the lines were first shown (staggered entrance)
    shown: Option<Instant>,
}

impl LyricsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |this, _, ev: &PlayerEvent, cx| {
            if matches!(ev, PlayerEvent::Track) {
                this.sync_song(cx);
            }
        })
        .detach();
        let mut v = Self {
            song: None,
            data: Loadable::Loading,
            items: vec![],
            scroll: SmoothScroll::new(),
            geo: Default::default(),
            placed: false,
            last_active: None,
            browsing: false,
            idle_task: None,
            refine_task: None,
            anim: vec![],
            hov: vec![],
            lag: vec![],
            lag_v: vec![],
            lag_wait: vec![],
            hovered: None,
            focus: 1.,
            last_tick: None,
            shown: None,
        };
        v.sync_song(cx);
        v
    }

    /// Loads lyrics when the playing song changes.
    fn sync_song(&mut self, cx: &mut Context<Self>) {
        let song = state::player(cx).read(cx).current().cloned();
        if song.as_ref().map(|s| &s.id) == self.song.as_ref() {
            return;
        }
        self.song = song.as_ref().map(|s| s.id.clone());
        self.items.clear();
        self.geo.borrow_mut().clear();
        self.placed = false;
        self.last_active = None;
        self.browsing = false;
        self.anim.clear();
        self.hov.clear();
        self.lag.clear();
        self.lag_v.clear();
        self.lag_wait.clear();
        self.hovered = None;
        self.shown = None;
        self.scroll.clear_user_scroll();
        self.scroll.reset();
        self.refine_task = None;
        let Some(song) = song else {
            self.data = Loadable::Ready(None);
            return cx.notify();
        };
        self.data = Loadable::Loading;
        let settings = config::load::<Settings>("settings.json");
        let (online, words) = (settings.online_lyrics, settings.word_sync);
        let id = song.id.clone();
        state::fetch(
            cx,
            move |c| Ok(crate::lyrics::resolve(c, &song, online, words)),
            move |this: &mut Self, res, cx| {
                if this.song.as_deref() != Some(id.as_str()) {
                    return; // the song changed meanwhile
                }
                let lyr = res.ok().flatten().map(Arc::new);
                this.items = lyr.as_ref().map(|l| build_items(l)).unwrap_or_default();
                if let Some(l) = &lyr
                    && l.synced
                    && !l.exact_words
                    && l.lines.iter().any(|x| !x.words.is_empty())
                {
                    this.refine(id.clone(), l.clone(), cx);
                }
                this.data = Loadable::Ready(lyr);
            },
        );
        cx.notify();
    }

    /// Matches estimated word timing to the song's audio, once the player has
    /// the whole file (it downloads it anyway, so usually nothing is fetched
    /// twice). Streams the player can't keep (transcoded, no known length) get
    /// a small copy of their own.
    fn refine(&mut self, id: String, lyr: Arc<Lyrics>, cx: &mut Context<Self>) {
        let client = state::client(cx);
        self.refine_task = Some(cx.spawn(async move |this, cx| {
            let mut env = crate::vocals::cached(&id);
            if env.is_none() {
                let mut bytes = None;
                let mut missing = 0;
                // up to a few minutes for a slow download
                for _ in 0..360 {
                    match crate::audio::recent(&id) {
                        crate::audio::Recent::Ready(b) => {
                            bytes = Some(b);
                            break;
                        }
                        crate::audio::Recent::Downloading => missing = 0,
                        crate::audio::Recent::Unavailable => missing += 1,
                    }
                    if missing >= 6 {
                        let (Some(c), key) = (client.clone(), id.clone()) else { return };
                        bytes = cx.background_executor().spawn(async move { crate::vocals::fetch_copy(&c, &key) }).await;
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                }
                let Some(bytes) = bytes else { return };
                let key = id.clone();
                env = cx.background_executor().spawn(async move { crate::vocals::analyse_file(&key, bytes) }).await;
            }
            let Some(env) = env else { return };
            let refined = cx.background_executor().spawn(async move { crate::vocals::refine(&lyr, &env) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.song.as_deref() == Some(id.as_str()) {
                    this.data = Loadable::Ready(Some(Arc::new(refined)));
                    cx.notify();
                }
            });
        }));
    }

    fn active(&self, lyr: &Lyrics, ms: f64) -> Option<usize> {
        if !lyr.synced {
            return None;
        }
        let mut idx = None;
        for (i, it) in self.items.iter().enumerate() {
            let start = match it {
                Item::Line(l) => lyr.lines[*l].start,
                Item::Break { start, .. } => Some(*start),
            };
            match start {
                Some(s) if s <= ms => idx = Some(i),
                Some(_) => break,
                None => {}
            }
        }
        // an interlude ends when the next line starts
        if let Some(i) = idx
            && let Item::Break { end, .. } = self.items[i]
            && ms >= end
        {
            idx = Some((i + 1).min(self.items.len() - 1));
        }
        idx
    }

    /// Scroll position that puts item `i` about a third of the way down.
    fn target(&self, i: usize) -> Option<f32> {
        let geo = self.geo.borrow();
        let (top, h) = *geo.get(i)?;
        let view_h = f32::from(self.scroll.handle.bounds().size.height);
        Some(top + h / 2. - view_h * 0.36)
    }
}

/// Instrumental gaps (blank LRC lines, long intros) become interlude items.
fn build_items(l: &Lyrics) -> Vec<Item> {
    if !l.synced {
        return (0..l.lines.len()).map(Item::Line).collect();
    }
    let mut out = Vec::new();
    let first = l.lines.iter().find(|x| !x.text.trim().is_empty()).and_then(|x| x.start);
    if let Some(f) = first.filter(|f| *f > 5000.) {
        out.push(Item::Break { start: 0., end: f });
    }
    for (i, line) in l.lines.iter().enumerate() {
        if !line.text.trim().is_empty() {
            out.push(Item::Line(i));
            continue;
        }
        let next = l.lines[i + 1..].iter().find(|x| !x.text.trim().is_empty()).and_then(|x| x.start);
        if let (Some(s), Some(n)) = (line.start, next)
            && n - s > 3500.
        {
            out.push(Item::Break { start: s, end: n });
        }
    }
    out
}

/// How one lyric line is drawn this frame.
struct LinePaint {
    text: SharedString,
    font: f32,
    line_h: f32,
    weight: FontWeight,
    color: Hsla,
    alpha: f32,
    /// radius of the fake blur, px
    blur: f32,
    /// how far the line still is from being the active one (0..1): the
    /// unsung words fade from the inactive look instead of dipping darker
    settle: f32,
    /// word-synced active line: one entry per word
    sweep: Option<Vec<WordSpan>>,
}

/// A transparent copy of the text gives the layout (height, wrapping); a
/// canvas on top paints it: plain, blurred, or with a soft-edged sweep that
/// glides through each word (like a gradient clipped to the text).
fn painted_line(p: LinePaint) -> impl IntoElement {
    let text = p.text.clone();
    div()
        .relative()
        .w_full()
        .text_size(px(p.font))
        .line_height(px(p.line_h))
        .font_weight(p.weight)
        .child(div().text_color(gpui::transparent_black()).child(text))
        .child(canvas(|_, _, _| {}, move |b, _, window, cx| paint_line(&p, b, window, cx)).absolute().top_0().left_0().size_full())
}

fn paint_line(p: &LinePaint, b: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    // skip lines scrolled out of view
    if window.content_mask().bounds.intersect(&b).size.height <= px(0.) || p.alpha <= 0.003 {
        return;
    }
    let mut style = window.text_style();
    style.font_weight = p.weight;
    let fs = px(p.font);
    let lh = px(p.line_h.round());
    let len = p.text.len();
    let shape = |color: Hsla, window: &mut Window| -> Option<WrappedLine> {
        let mut run = style.to_run(len);
        run.color = color;
        window.text_system().shape_text(p.text.clone(), fs, &[run], Some(b.size.width), None).ok()?.into_iter().next()
    };
    let draw = |line: &WrappedLine, at: Point<Pixels>, window: &mut Window, cx: &mut App| {
        let _ = line.paint(at, lh, TextAlign::Left, None, window, cx);
    };

    if let Some(words) = &p.sweep {
        let Some(dim) = shape(p.color.opacity(p.alpha * (0.3 + 0.7 * p.settle)), window) else { return };
        let Some(lit) = shape(p.color.opacity(p.alpha), window) else { return };
        let pad = px(24.); // room for glyph overhang
        let lift_max = p.font * 0.05;
        let rows = (f32::from(b.size.height) / f32::from(lh)).round().max(1.) as usize;
        let starts: Vec<Option<Point<Pixels>>> = words.iter().map(|w| start_of(&lit, w.start, lh)).collect();
        for (k, w) in words.iter().enumerate() {
            let Some(ps) = starts[k] else { continue };
            // each word owns its row from where it starts to where the next one
            // starts (spaces included); the first and last on a row reach the edges
            let first = k == 0 || starts[k - 1].is_none_or(|q| q.y != ps.y);
            let x0 = if first { -pad } else { ps.x };
            let x1 = starts.get(k + 1).copied().flatten().filter(|q| q.y == ps.y).map_or(b.size.width + pad, |q| q.x);
            let row = (f32::from(ps.y) / f32::from(lh)).round() as usize;
            let y0 = if row == 0 { -pad } else { ps.y };
            let y1 = if row + 1 >= rows { ps.y + lh + pad } else { ps.y + lh };
            let seg = Bounds::new(b.origin + point(x0, y0), size(x1 - x0, y1 - y0));
            let ww = lit.position_for_index(w.end, lh).filter(|q| q.y == ps.y).map_or(b.size.width - ps.x, |q| q.x - ps.x).max(px(1.));

            // the word rises a little as it's sung and stays up
            let e = smooth(w.p);
            let at = b.origin + point(px(0.), px(-lift_max * e));
            let clip = |m: Bounds<Pixels>| m.intersect(&seg);
            let paint_in = |line: &WrappedLine, m: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                let m = clip(m);
                if m.size.width > px(0.) && m.size.height > px(0.) {
                    window.with_content_mask(Some(ContentMask { bounds: m }), |window| draw(line, at, window, cx));
                }
            };

            // a soft edge travels from before the word to past its end
            let edge = (ww * 0.3).max(px(14.));
            let head = ps.x - edge + (ww + edge) * w.p;
            let solid_end = head.max(ps.x).min(ps.x + ww);

            // long held words glow while they're sung: a halo of faint copies
            if w.dur >= GLOW_MS && w.p > 0. {
                let g = smooth((w.p / 0.35).min(1.)) * (1. - smooth(((w.p - 0.75) / 0.25).clamp(0., 1.)));
                if g > 0.01 {
                    if let Some(halo) = shape(p.color.opacity(0.07 * g * p.alpha), window) {
                        let r = p.font * 0.09;
                        let m =
                            Bounds::new(b.origin + point(ps.x - px(r * 2.), ps.y - px(r * 2. + lift_max)), size(ww + px(r * 4.), lh + px(r * 4.)));
                        window.with_content_mask(Some(ContentMask { bounds: m }), |window| {
                            for j in 0..10 {
                                let ang = j as f32 / 10. * std::f32::consts::TAU;
                                let rr = if j % 2 == 0 { r } else { r * 0.55 };
                                draw(&halo, at + point(px(ang.cos() * rr), px(ang.sin() * rr)), window, cx);
                            }
                        });
                    }
                }
            }

            paint_in(&dim, seg, window, cx);
            if w.p >= 1. {
                paint_in(&lit, seg, window, cx);
                continue;
            }
            if w.p <= 0. {
                continue;
            }
            paint_in(&lit, Bounds::new(b.origin + point(x0, y0), size(solid_end - x0, y1 - y0)), window, cx);
            const N: usize = 10;
            for j in 0..N {
                let a = 1. - (j as f32 + 0.5) / N as f32;
                let s0 = (head + edge * (j as f32 / N as f32)).max(solid_end);
                let s1 = (head + edge * ((j + 1) as f32 / N as f32)).min(ps.x + ww);
                if s1 <= s0 {
                    continue;
                }
                let Some(l) = shape(p.color.opacity(p.alpha * a), window) else { return };
                paint_in(&l, Bounds::new(b.origin + point(s0, y0), size(s1 - s0, y1 - y0)), window, cx);
            }
        }
        return;
    }

    if p.blur > 0.25 {
        // centre + two rings of faint copies; per-copy alpha chosen so the
        // fully-overlapped core reaches the target opacity
        const RINGS: [(f32, usize, f32); 2] = [(0.5, 6, 0.), (1.0, 8, 0.39)];
        let n = 1 + RINGS.iter().map(|r| r.1).sum::<usize>();
        let per = 1. - (1. - p.alpha.min(0.98)).powf(1. / n as f32);
        let Some(l) = shape(p.color.opacity(per), window) else { return };
        draw(&l, b.origin, window, cx);
        let r = p.blur * 1.4;
        for (scale, count, phase) in RINGS {
            for k in 0..count {
                let ang = phase + k as f32 / count as f32 * std::f32::consts::TAU;
                let off = point(px(ang.cos() * r * scale), px(ang.sin() * r * scale));
                draw(&l, b.origin + off, window, cx);
            }
        }
        return;
    }

    if let Some(l) = shape(p.color.opacity(p.alpha), window) {
        draw(&l, b.origin, window, cx);
    }
}

/// Where the glyph at byte `index` is drawn. GPUI's `position_for_index` puts an
/// index that sits exactly on a wrap at the end of the row above (right for a
/// caret after the last word, wrong for the first word of the next row), so the
/// word that starts a wrapped row was painted off the right edge and clipped
/// away until the line stopped being active.
fn start_of(line: &WrappedLine, index: usize, lh: Pixels) -> Option<Point<Pixels>> {
    if index > line.len() {
        return None;
    }
    let layout = &line.unwrapped_layout;
    let boundaries = line.wrap_boundaries.iter().map(|b| layout.runs[b.run_ix].glyphs[b.glyph_ix].index);
    // the boundary glyph is the first one on its new row
    let (row, row_start) = boundaries.take_while(|&b| b <= index).enumerate().last().map_or((0, 0), |(i, b)| (i + 1, b));
    Some(point(layout.x_for_index(index) - layout.x_for_index(row_start), lh * row as f32))
}

/// A word of the line being sung.
struct WordSpan {
    /// byte range in the display text
    start: usize,
    end: usize,
    /// progress 0..1
    p: f32,
    /// how long it's held, ms
    dur: f64,
}

/// Where each word sits in the display text and how far it's been sung.
fn word_spans(text: &str, words: &[crate::lyrics::Word], ms: f64) -> Vec<WordSpan> {
    let mut out = Vec::with_capacity(words.len());
    let mut pos = 0usize;
    for w in words {
        let wt = w.text.trim();
        if wt.is_empty() {
            continue;
        }
        let Some(rel) = text[pos..].find(wt) else { continue };
        let start = pos + rel;
        let end = start + wt.len();
        pos = end;
        let p = if ms <= w.start {
            0.
        } else if ms >= w.end {
            1.
        } else {
            ((ms - w.start) / (w.end - w.start).max(1.)) as f32
        };
        out.push(WordSpan { start, end, p, dur: w.end - w.start });
    }
    out
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// Opacity of a line `d` lines away from the one being sung (continuous so
/// it can be animated).
fn alpha_for(d: f32) -> f32 {
    if d <= 1. { 1. - 0.57 * d } else { 0.5 - 0.07 * d.min(4.) }
}

impl Render for LyricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let lyr = match &self.data {
            Loadable::Loading => {
                return div().size_full().flex().items_center().justify_center().text_color(t.text_3).child("Loading lyrics…").into_any_element();
            }
            Loadable::Failed(_) | Loadable::Ready(None) => return empty(&t).into_any_element(),
            Loadable::Ready(Some(l)) => l.clone(),
        };

        let player = state::player(cx);
        let (pos, playing) = {
            let p = player.read(cx);
            (p.live_position(), p.playing)
        };
        let ms = pos * 1000. + lyr.offset + LEAD_MS;
        let active = self.active(&lyr, ms);

        // browsing: the user scrolled recently, so don't follow and don't blur
        let since = self.scroll.since_user_scroll();
        let browsing = lyr.synced && since.is_some_and(|s| s < IDLE);
        if browsing && self.idle_task.is_none() {
            let wait = IDLE - since.unwrap_or(0.) + 0.05;
            self.idle_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs_f32(wait)).await;
                let _ = this.update(cx, |this, cx| {
                    this.idle_task = None;
                    cx.notify();
                });
            }));
        }
        let was_browsing = std::mem::replace(&mut self.browsing, browsing);

        if lyr.synced {
            let have_geo = self.geo.borrow().len() == self.items.len() && !self.items.is_empty();
            if !self.placed {
                // open straight onto the current line (needs one frame to measure)
                if have_geo {
                    if let Some(y) = active.and_then(|a| self.target(a)) {
                        self.scroll.jump_to(y);
                    }
                    self.placed = true;
                } else {
                    window.request_animation_frame();
                }
            } else if !browsing && (active != self.last_active || was_browsing) {
                if let (Some(a), Some(y)) = (active, active.and_then(|a| self.target(a))) {
                    let before = -f32::from(self.scroll.handle.offset().y);
                    let view_h = f32::from(self.scroll.handle.bounds().size.height);
                    let near = (y - before).abs() < view_h * 0.9;
                    if was_browsing || !near || self.lag.len() != self.items.len() {
                        // coming back from browsing, or a big seek: one smooth glide
                        self.scroll.glide_to(y, 0.75);
                    } else {
                        // jump, then let each line spring after it (see module docs)
                        self.scroll.jump_to(y);
                        let moved = -f32::from(self.scroll.handle.offset().y) - before;
                        for i in 0..self.items.len() {
                            self.lag[i] += moved;
                            self.lag_wait[i] = (i as f32 - a as f32 + 1.).clamp(0., 8.) * STAGGER;
                        }
                    }
                }
            }
            self.last_active = active;
            if playing {
                window.request_animation_frame(); // word sweep and interlude dots
            }
        }

        // ease every line towards where it should be
        let now = Instant::now();
        let dt = self.last_tick.map(|l| (now - l).as_secs_f32()).unwrap_or(0.).min(0.1);
        self.last_tick = Some(now);
        let k = 1. - (-dt / EASE).exp();
        let n = self.items.len();
        let target = |i: usize| active.map(|a| a.abs_diff(i)).unwrap_or(3).min(6) as f32;
        if self.anim.len() != n {
            self.anim = (0..n).map(target).collect();
            self.hov = vec![0.; n];
        }
        let mut moving = false;
        for i in 0..n {
            let (d, h) = (target(i), if self.hovered == Some(i) && active != Some(i) { 1. } else { 0. });
            self.anim[i] += (d - self.anim[i]) * k;
            self.hov[i] += (h - self.hov[i]) * k;
            moving |= (d - self.anim[i]).abs() > 0.004 || (h - self.hov[i]).abs() > 0.004;
            if (d - self.anim[i]).abs() <= 0.004 {
                self.anim[i] = d;
            }
        }
        if self.lag.len() != n {
            self.lag = vec![0.; n];
            self.lag_v = vec![0.; n];
            self.lag_wait = vec![0.; n];
        }
        for i in 0..n {
            if self.lag[i] == 0. && self.lag_v[i] == 0. {
                continue;
            }
            moving = true;
            let mut left = dt;
            if self.lag_wait[i] > 0. {
                let w = self.lag_wait[i].min(left);
                self.lag_wait[i] -= w;
                left -= w;
            }
            // small fixed steps keep the spring stable at any frame rate
            while left > 0. {
                let h = left.min(1. / 240.);
                left -= h;
                let acc = -SPRING_K * self.lag[i] - SPRING_C * self.lag_v[i];
                self.lag_v[i] += acc * h;
                self.lag[i] += self.lag_v[i] * h;
            }
            if self.lag[i].abs() < 0.25 && self.lag_v[i].abs() < 4. {
                self.lag[i] = 0.;
                self.lag_v[i] = 0.;
            }
        }
        let focus_target = if browsing { 0. } else { 1. };
        self.focus += (focus_target - self.focus) * k;
        moving |= (focus_target - self.focus).abs() > 0.004;
        if self.placed && self.shown.is_none() {
            self.shown = Some(now);
        }
        let shown_for = self.shown.map(|s| (now - s).as_secs_f32());
        if moving || shown_for.is_some_and(|s| s < 1.4) || !self.placed {
            window.request_animation_frame();
        }

        // which items are near the viewport
        let view_top = -f32::from(self.scroll.handle.offset().y);
        let view_h = f32::from(self.scroll.handle.bounds().size.height).max(600.);
        let first_near = {
            let geo = self.geo.borrow();
            (0..n).find(|&i| geo.get(i).is_some_and(|(top, h)| top + h > view_top)).unwrap_or(0)
        };
        self.geo.borrow_mut().resize(n, (0., 0.));

        // same sizing as the original: clamp(26px, 2.7vw, 40px)
        let vw = f32::from(window.viewport_size().width);
        let font = if lyr.synced { (vw * 0.027).clamp(26., 40.) } else { (vw * 0.02).clamp(21., 29.) };
        let font = (font * 2.).round() / 2.; // whole and half pixels only (see font_px below)
        let line_h = font * 1.22;
        let word_ms = pos * 1000. + lyr.offset + WORD_LEAD_MS;
        let me = cx.entity().downgrade();
        let mut children: Vec<AnyElement> = Vec::with_capacity(n + 1);
        for (i, item) in self.items.iter().enumerate() {
            let d = self.anim[i];
            let is_active = active == Some(i);
            // staggered rise-in when the lyrics first appear
            let (enter, rise) = match shown_for {
                Some(s) => {
                    let rank = i.saturating_sub(first_near).min(14) as f32;
                    let p = ((s - rank * 0.035) / 0.7).clamp(0., 1.);
                    let e = 1. - (1. - p).powi(4);
                    (e, 14. * (1. - e))
                }
                None => (0., 14.),
            };
            let shift = rise + self.lag[i];
            let fade = edge_fade(self.geo.borrow().get(i).map(|(top, h)| (top + shift, *h)), view_top, view_h) * enter;
            let measure = {
                let geo = self.geo.clone();
                let handle = self.scroll.handle.clone();
                canvas(
                    move |b: Bounds<Pixels>, _, _| {
                        // record the laid-out place, without the animation offset
                        let c = handle.bounds();
                        let top = f32::from(b.origin.y) - f32::from(c.origin.y) - f32::from(handle.offset().y) - shift;
                        if let Some(slot) = geo.borrow_mut().get_mut(i) {
                            *slot = (top, f32::from(b.size.height));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
            };

            match item {
                Item::Break { start, end } => {
                    let len = (end - start).max(1.);
                    let out_ms = 700f64.min(len * 0.25);
                    let p = ((ms - start) / (len - out_ms)).clamp(0., 1.) as f32;
                    let out = (1. - (end - ms) / out_ms).clamp(0., 1.) as f32;
                    let breathe = 1. + 0.03 * ((pos as f32) * std::f32::consts::TAU / 3.2).sin();
                    let grow = (1. - d).clamp(0., 1.); // eases in/out with the line transition
                    let scale = if !is_active {
                        1.
                    } else if out < 0.4 {
                        breathe * (1. + out / 0.4 * 0.1)
                    } else {
                        1.1 * (1. - (out - 0.4) / 0.6)
                    };
                    let size_px = (9. + 3. * grow) * scale;
                    let dots = (0..3).map(|k| {
                        let f = if is_active { (p * 3. - k as f32).clamp(0., 1.) } else { 0. };
                        div().size(px(size_px)).rounded_full().bg(t.text.opacity(0.3 + 0.7 * f))
                    });
                    children.push(
                        div()
                            .relative()
                            .top(px(shift))
                            .h(px(26. + 20. * grow))
                            .flex()
                            .items_center()
                            .gap(px((10. + grow) * scale.max(0.01)))
                            .pl(px(18.))
                            .opacity(alpha_for(d).max(0.5 * grow + (1. - grow) * alpha_for(d)) * fade)
                            .children(dots)
                            .child(measure)
                            .into_any_element(),
                    );
                }
                Item::Line(li) => {
                    let line = &lyr.lines[*li];
                    let h = self.hov[i];
                    let alpha = if !lyr.synced { 0.88 } else { alpha_for(d) + (0.75 - alpha_for(d)) * h * (1. - (1. - d).clamp(0., 1.)) };
                    let blur = if lyr.synced { d * 0.85 * self.focus * (1. - h) } else { 0. };
                    // inactive lines sit at 96.5%: font and wrap width shrink together,
                    // so wrapping never changes (like a CSS scale)
                    let scale = if lyr.synced { 1. - 0.035 * d.min(1.) } else { 1. };
                    // font sizes in 0.1 px steps: every size is rasterised (and kept)
                    // by GPUI, so a continuous size animation would redraw the glyphs
                    // every frame and grow the glyph cache without end
                    let font_px = (font * scale * 10.).round() / 10.;
                    let scale = font_px / font;
                    let sweep = (is_active && !line.words.is_empty()).then(|| word_spans(&line.text, &line.words, word_ms));
                    let body = painted_line(LinePaint {
                        text: SharedString::from(line.text.clone()),
                        font: font_px,
                        line_h: line_h * scale,
                        weight: if lyr.synced { FontWeight::EXTRA_BOLD } else { FontWeight::BOLD },
                        color: t.text,
                        alpha: alpha * fade,
                        blur,
                        settle: d.min(1.),
                        sweep,
                    });
                    let start = line.start;
                    let offset = lyr.offset;
                    let synced = lyr.synced;
                    let scroll = self.scroll.clone();
                    let hover = t.hover;
                    let me = me.clone();
                    children.push(
                        div()
                            .id(ElementId::Name(format!("ly-{i}").into()))
                            .relative()
                            .top(px(shift))
                            .ml(px(-14.))
                            .mb(px(6.))
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(14.))
                            .when(synced && !is_active, |d| d.cursor_pointer().hover(move |s| s.bg(hover.opacity(0.7))))
                            .on_hover(move |on, _, cx| {
                                let _ = me.update(cx, |this, cx| {
                                    if *on {
                                        this.hovered = Some(i);
                                    } else if this.hovered == Some(i) {
                                        this.hovered = None;
                                    }
                                    cx.notify();
                                });
                            })
                            .on_click(move |_, _, cx| {
                                if let (true, Some(s)) = (synced, start) {
                                    scroll.clear_user_scroll();
                                    state::player(cx).update(cx, |p, cx| p.seek(((s - offset) / 1000.).max(0.), cx));
                                }
                            })
                            .child(div().w(relative(scale)).child(body))
                            .child(measure)
                            .into_any_element(),
                    );
                }
            }
        }

        let src = match lyr.source {
            Source::Server => "Lyrics from your library",
            Source::Lrclib => "Lyrics from LRCLIB",
        };
        let detail = if !lyr.synced {
            " · not synced"
        } else if lyr.exact_words {
            " · word-synced"
        } else if lyr.audio_words {
            " · word timing matched to the audio"
        } else {
            " · word timing estimated"
        };
        children.push(div().mt(px(36.)).text_size(px(12.5)).text_color(t.text_3).child(format!("{src}{detail}")).into_any_element());

        // generous padding so the first and last lines can reach the focus point
        let pad = view_h * 0.36;
        scroll_page_bare("lyrics-scroll", &self.scroll, div().pt(px(pad)).pb(px(pad)).pr(px(24.)).children(children)).into_any_element()
    }
}

/// 1 in the middle of the viewport, easing to 0 over the top and bottom 18%.
fn edge_fade(geo: Option<(f32, f32)>, view_top: f32, view_h: f32) -> f32 {
    let Some((top, h)) = geo else { return 1. };
    if view_h <= 0. {
        return 1.;
    }
    let mid = (top + h / 2. - view_top) / view_h;
    let band = 0.18;
    let f = if mid < band {
        mid / band
    } else if mid > 1. - band {
        (1. - mid) / band
    } else {
        1.
    };
    let f = f.clamp(0., 1.);
    f * f * (3. - 2. * f) // smoothstep
}

fn empty(t: &crate::theme::Theme) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .child(icon("lyrics", 40., t.text_3))
        .child(div().text_size(px(19.)).font_weight(gpui::FontWeight::BOLD).text_color(t.text).child("No lyrics for this song"))
        .child(
            div()
                .max_w(px(380.))
                .text_center()
                .text_size(px(14.))
                .text_color(t.text_2)
                .child("Navidrome reads lyrics from embedded tags and from .lrc / .txt files next to your music."),
        )
}
