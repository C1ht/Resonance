//! Desktop notification when the song changes (cover, title, artist · album).
//! Only while the window is in the background: in front, you can see it.
//! Each new song replaces the previous notification instead of stacking.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::api::{Client, Song};

/// Kept up to date by the root view (window activation).
pub static WINDOW_ACTIVE: AtomicBool = AtomicBool::new(true);
/// Id of the last notification, so the next one replaces it.
static LAST_ID: AtomicU32 = AtomicU32::new(0);

/// Notification servers read a little markup in the body: escape it.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn song_changed(song: &Song, client: Option<Arc<Client>>, cx: &mut gpui::App) {
    // RESONANCE_NO_NOTIFY: test runs must not pop up on the user's desktop
    if WINDOW_ACTIVE.load(Ordering::Relaxed) || std::env::var_os("RESONANCE_NO_NOTIFY").is_some() {
        return;
    }
    let title = song.title.clone();
    let body = [song.artist.clone(), song.album.clone()].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let art = song.cover_art.clone();
    cx.background_executor()
        .spawn(async move {
            let image = art.and_then(|a| cover_file(&a, client.as_deref()));
            show(&title, &escape(&body), image);
        })
        .detach();
}

fn cache_path(art: &str) -> Option<std::path::PathBuf> {
    let dir = dirs::cache_dir()?.join("resonance-rust").join("notify");
    let safe: String = art.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    Some(dir.join(format!("{safe}.img")))
}

/// The cover if it's already on disk (no network).
pub fn cached_cover(art: &str) -> Option<std::path::PathBuf> {
    crate::offline::local_cover(art).or_else(|| cache_path(art).filter(|p| p.exists()))
}

/// A local file with the cover (downloaded copy, or fetched once into the cache).
/// Also used for the MPRIS art (blocking: call off the UI thread).
pub fn cover_file(art: &str, client: Option<&Client>) -> Option<std::path::PathBuf> {
    if let Some(p) = cached_cover(art) {
        return Some(p);
    }
    let path = cache_path(art)?;
    let dir = path.parent()?.to_path_buf();
    let c = client?;
    let bytes = c.bytes(&c.cover_url(art, 256)).ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

#[cfg(target_os = "linux")]
fn show(title: &str, body: &str, image: Option<std::path::PathBuf>) {
    let mut n = notify_rust::Notification::new();
    n.appname("Resonance").summary(title).body(body).timeout(notify_rust::Timeout::Milliseconds(5000));
    n.hint(notify_rust::Hint::Category("x-gnome.music".into()));
    n.hint(notify_rust::Hint::Transient(true));
    match image {
        Some(p) => n.image_path(&p.to_string_lossy()),
        None => n.icon("audio-x-generic"),
    };
    let prev = LAST_ID.load(Ordering::Relaxed);
    if prev != 0 {
        n.id(prev);
    }
    if let Ok(h) = n.show() {
        LAST_ID.store(h.id(), Ordering::Relaxed);
    }
}

#[cfg(not(target_os = "linux"))]
fn show(_title: &str, _body: &str, _image: Option<std::path::PathBuf>) {}
