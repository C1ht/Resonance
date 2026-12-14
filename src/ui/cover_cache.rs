//! A bounded image cache for cover art.
//!
//! Without one, GPUI keeps every `img(url)` it has ever loaded: the decoded
//! image stays in the global asset cache and its texture stays in each window's
//! GPU atlas for the life of the app. Every cover (at every requested size)
//! seen while browsing piled up, so VRAM grew without end.
//!
//! This cache budgets decoded bytes. Eviction must never drop an image that's
//! still on screen: page views render `.cached()`, and a replayed paint draws
//! from the old atlas tile without calling `load`, so "not loaded lately" does
//! not mean "not visible". When over budget it therefore:
//! 1. (next frame) bumps the epoch and refreshes every window, so one full
//!    frame re-renders everything and stamps each image that's actually shown;
//! 2. (a later frame, ≥ `SETTLE` after, so other windows have drawn too) drops
//!    the least recently used images that weren't stamped, then refreshes the
//!    windows again so no cached view replays a dropped tile.
//!
//! Attach it per image (`img(..).image_cache(&cover_cache::get(cx))`), not with
//! an `image_cache()` element: deferred overlays paint outside that element's
//! scope, and cached views lay out outside it too.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Entity, Global, ImageCache, ImageCacheError, ImageCacheItem, RenderImage, Resource, WeakEntity, Window};
use std::sync::Arc;

/// Start evicting above this many decoded bytes (≈ the GPU memory they take).
const BUDGET: usize = 160 << 20;
/// Evict down to this.
const TARGET: usize = 112 << 20;
/// An audit whose window closed before its next frame never finishes; give up on it after this.
const STUCK: Duration = Duration::from_secs(5);
/// Time for every window to draw its refreshed frame before evicting.
const SETTLE: Duration = Duration::from_millis(300);
/// Minimum gap between audits; longer when what's on screen alone is over budget.
const GAP: Duration = Duration::from_secs(2);
const BACKOFF: Duration = Duration::from_secs(30);

struct Entry {
    item: ImageCacheItem,
    /// epoch of the last `load`
    used: u64,
    /// load counter at the last `load` (eviction order)
    last: u64,
    /// decoded size, 0 until loaded
    bytes: usize,
}

pub struct CoverCache {
    me: WeakEntity<CoverCache>,
    items: HashMap<u64, Entry>,
    epoch: u64,
    tick: u64,
    bytes: usize,
    /// when the running audit started
    auditing: Option<Instant>,
    next_audit: Instant,
    budget: (usize, usize),
    /// debug: when each evicted image was dropped, to catch evicting something on screen
    #[cfg(debug_assertions)]
    evicted: HashMap<u64, Instant>,
}

struct Shared(Entity<CoverCache>);
impl Global for Shared {}

pub fn init(cx: &mut App) {
    // debug: RESONANCE_COVER_BUDGET_MB=<n> (evicts down to 70% of it) to exercise eviction
    #[cfg(debug_assertions)]
    let budget = std::env::var("RESONANCE_COVER_BUDGET_MB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .map_or((BUDGET, TARGET), |mb| (mb << 20, (mb << 20) * 7 / 10));
    #[cfg(not(debug_assertions))]
    let budget = (BUDGET, TARGET);
    let cache = cx.new(|cx| CoverCache {
        me: cx.weak_entity(),
        items: HashMap::new(),
        epoch: 0,
        tick: 0,
        bytes: 0,
        auditing: None,
        next_audit: Instant::now(),
        budget,
        #[cfg(debug_assertions)]
        evicted: HashMap::new(),
    });
    cx.set_global(Shared(cache));
}

pub fn get(cx: &App) -> Entity<CoverCache> {
    cx.global::<Shared>().0.clone()
}

fn image_bytes(img: &RenderImage) -> usize {
    (0..img.frame_count()).map(|i| img.as_bytes(i).map_or(0, <[u8]>::len)).sum::<usize>().max(1)
}

/// Marks every window for a full re-render (no cached view replays).
fn refresh_all(window: &mut Window, cx: &mut App) {
    window.refresh();
    for handle in cx.windows() {
        // fails for `window` itself (it's checked out while we run): already done
        let _ = handle.update(cx, |_, w, _| w.refresh());
    }
}

impl ImageCache for CoverCache {
    fn load(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let (epoch, key) = (self.epoch, gpui::hash(resource));
        self.tick += 1;
        #[cfg(debug_assertions)]
        if !self.items.contains_key(&key)
            && let Some(at) = self.evicted.remove(&key)
            && at.elapsed() < Duration::from_secs(1)
        {
            eprintln!("[cover-cache] {resource:?} requested {:?} after it was evicted (was it on screen?)", at.elapsed());
        }
        let entry = self.items.entry(key).or_insert_with(|| Entry { item: ImageCacheItem::new(resource, cx), used: epoch, last: 0, bytes: 0 });
        entry.used = epoch;
        entry.last = self.tick;
        let res = entry.item.use_image(window);
        if entry.bytes == 0
            && let Some(Ok(img)) = &res
        {
            entry.bytes = image_bytes(img);
            self.bytes += entry.bytes;
        }
        // this runs mid-draw, where refresh() is ignored and dropping tiles is unsafe:
        // the audit happens on the next frames
        if self.auditing.is_some_and(|at| at.elapsed() > STUCK) {
            self.auditing = None;
        }
        if self.bytes > self.budget.0 && self.auditing.is_none() && Instant::now() >= self.next_audit {
            self.auditing = Some(Instant::now());
            let me = self.me.clone();
            window.on_next_frame(move |window, cx| start_audit(me, window, cx));
        }
        res
    }
}

fn start_audit(me: WeakEntity<CoverCache>, window: &mut Window, cx: &mut App) {
    if me.update(cx, |c, _| c.epoch += 1).is_err() {
        return;
    }
    refresh_all(window, cx);
    let since = Instant::now();
    window.on_next_frame(move |window, cx| finish_audit(me, since, window, cx));
}

fn finish_audit(me: WeakEntity<CoverCache>, since: Instant, window: &mut Window, cx: &mut App) {
    if since.elapsed() < SETTLE {
        window.on_next_frame(move |window, cx| finish_audit(me, since, window, cx));
        return;
    }
    let Some(cache) = me.upgrade() else { return };
    let dropped = cache.update(cx, |c, cx| {
        let epoch = c.epoch;
        // not shown in the refreshed frame, oldest first
        let mut stale: Vec<(u64, u64, usize)> = c.items.iter().filter(|(_, e)| e.used < epoch).map(|(k, e)| (*k, e.last, e.bytes)).collect();
        stale.sort_by_key(|&(_, last, _)| last);
        let (items, before) = (c.items.len(), c.bytes);
        let mut dropped = 0;
        for (key, _, bytes) in stale {
            if bytes == 0 {
                // still loading (or failed) and off screen: drop it so it's retried when it comes back
                c.items.remove(&key);
                continue;
            }
            if c.bytes <= c.budget.1 {
                continue;
            }
            if let Some(e) = c.items.remove(&key) {
                if let Some(Ok(img)) = e.item.get() {
                    cx.drop_image(img, Some(window));
                }
                c.bytes -= e.bytes;
                dropped += 1;
                #[cfg(debug_assertions)]
                c.evicted.insert(key, Instant::now());
            }
        }
        #[cfg(debug_assertions)]
        eprintln!("[cover-cache] audit: {items} images, {} → {} KB, dropped {dropped}, {} left", before >> 10, c.bytes >> 10, c.items.len());
        #[cfg(not(debug_assertions))]
        let _ = (items, before);
        c.auditing = None;
        c.next_audit = Instant::now() + if c.bytes > c.budget.0 { BACKOFF } else { GAP };
        dropped
    });
    if dropped > 0 {
        refresh_all(window, cx);
    }
}
