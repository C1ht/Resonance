//! Offline library: songs downloaded in their original format (plus covers)
//! under ~/.local/share/resonance-rust/offline/<server>/. The player prefers a
//! local copy when one exists, so downloaded music plays without a network.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use crate::api::{Client, Song};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub song: Song,
    pub file: String,
    pub size: u64,
    pub added: u64,
}

#[derive(Default)]
struct State {
    server: String,
    entries: HashMap<String, Entry>,
    covers: HashSet<String>,
    queue: VecDeque<Song>,
    progress: HashMap<String, f32>,
    worker: bool,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

fn root(server: &str) -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("resonance-rust").join("offline").join(server)
}

/// Folder holding the current server's downloads (created if missing, so it can be opened).
pub fn folder() -> PathBuf {
    let server = STATE.lock().unwrap().server.clone();
    let dir = root(&server);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn index_path(server: &str) -> PathBuf {
    root(server).join("index.json")
}

fn save_index(st: &State) {
    let list: Vec<&Entry> = st.entries.values().collect();
    if let Ok(json) = serde_json::to_string(&list) {
        let p = index_path(&st.server);
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

/// Loads the index for a server (call when the active server changes).
pub fn load(server: &str) {
    let list: Vec<Entry> = std::fs::read_to_string(index_path(server)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let dir = root(server);
    let mut st = STATE.lock().unwrap();
    st.server = server.to_string();
    // drop entries whose files have gone missing
    st.entries = list.into_iter().filter(|e| dir.join(&e.file).exists()).map(|e| (e.song.id.clone(), e)).collect();
    st.covers = std::fs::read_dir(dir.join("covers"))
        .map(|rd| rd.filter_map(|e| e.ok()).filter_map(|e| e.file_name().to_str().map(|n| n.trim_end_matches(".img").to_string())).collect())
        .unwrap_or_default();
}

pub fn is_downloaded(id: &str) -> bool {
    STATE.lock().unwrap().entries.contains_key(id)
}

/// `file://` URL and extension of a local copy.
pub fn local(id: &str) -> Option<(String, Option<String>)> {
    let st = STATE.lock().unwrap();
    let e = st.entries.get(id)?;
    let path = root(&st.server).join(&e.file);
    Some((format!("file://{}", path.display()), e.song.suffix.clone()))
}

/// A downloaded cover, if any.
pub fn local_cover(cover_id: &str) -> Option<PathBuf> {
    let st = STATE.lock().unwrap();
    st.covers.contains(cover_id).then(|| root(&st.server).join("covers").join(format!("{cover_id}.img")))
}

/// Download progress (0..1) of a queued/active song.
pub fn progress(id: &str) -> Option<f32> {
    STATE.lock().unwrap().progress.get(id).copied()
}

pub fn busy() -> bool {
    let st = STATE.lock().unwrap();
    st.worker || !st.queue.is_empty()
}

/// Downloaded songs, newest first, and their total size.
pub fn list() -> (Vec<Song>, u64) {
    let st = STATE.lock().unwrap();
    let mut e: Vec<&Entry> = st.entries.values().collect();
    e.sort_by(|a, b| b.added.cmp(&a.added));
    (e.iter().map(|x| x.song.clone()).collect(), e.iter().map(|x| x.size).sum())
}

pub fn remove(ids: &[String]) {
    let mut st = STATE.lock().unwrap();
    let dir = root(&st.server);
    for id in ids {
        if let Some(e) = st.entries.remove(id) {
            let _ = std::fs::remove_file(dir.join(&e.file));
        }
    }
    save_index(&st);
}

/// Queues songs for download; a single background worker fetches them one by one.
/// `on_change` runs (on the worker thread) after each step so the UI can refresh.
pub fn download(c: Client, songs: Vec<Song>, on_change: impl Fn() + Send + 'static) {
    let start_worker = {
        let mut st = STATE.lock().unwrap();
        for s in songs {
            if !st.entries.contains_key(&s.id) && !st.queue.iter().any(|q| q.id == s.id) {
                st.progress.insert(s.id.clone(), 0.);
                st.queue.push_back(s);
            }
        }
        !std::mem::replace(&mut st.worker, true)
    };
    if !start_worker {
        return;
    }
    std::thread::spawn(move || {
        loop {
            let (song, server) = {
                let mut st = STATE.lock().unwrap();
                match st.queue.pop_front() {
                    Some(s) => (s, st.server.clone()),
                    None => {
                        st.worker = false;
                        break;
                    }
                }
            };
            let res = fetch_one(&c, &song, &server, &on_change);
            let mut st = STATE.lock().unwrap();
            st.progress.remove(&song.id);
            match res {
                Ok(entry) if st.server == server => {
                    st.entries.insert(song.id.clone(), entry);
                    if let Some(cv) = &song.cover_art {
                        st.covers.insert(cv.clone());
                    }
                    save_index(&st);
                }
                Ok(_) => {}
                Err(e) => eprintln!("[offline] couldn't download {}: {e}", song.title),
            }
            drop(st);
            on_change();
        }
    });
}

fn fetch_one(c: &Client, song: &Song, server: &str, on_change: &dyn Fn()) -> anyhow::Result<Entry> {
    let dir = root(server);
    std::fs::create_dir_all(dir.join("covers"))?;
    let ext = song.suffix.clone().unwrap_or_else(|| "bin".into());
    let file = format!("{}.{ext}", song.id.replace(['/', '\\'], "_"));
    let tmp = dir.join(format!("{file}.part"));
    let mut res = reqwest::blocking::Client::builder().timeout(None).build()?.get(c.download_url(&song.id)).send()?;
    anyhow::ensure!(res.status().is_success(), "HTTP {}", res.status());
    let total = res.content_length().or(song.size).unwrap_or(0).max(1);
    let mut out = std::fs::File::create(&tmp)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let mut last = 0.;
    loop {
        let n = std::io::Read::read(&mut res, &mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        done += n as u64;
        let p = (done as f32 / total as f32).min(1.);
        if p - last > 0.05 {
            last = p;
            STATE.lock().unwrap().progress.insert(song.id.clone(), p);
            on_change();
        }
    }
    out.flush()?;
    std::fs::rename(&tmp, dir.join(&file))?;
    if let Some(cv) = &song.cover_art {
        let path = dir.join("covers").join(format!("{cv}.img"));
        if !path.exists()
            && let Ok(bytes) = c.bytes(&c.cover_url(cv, 600))
        {
            let _ = std::fs::write(path, bytes);
        }
    }
    let added = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    Ok(Entry { song: song.clone(), file, size: done, added })
}

pub fn fmt_bytes(n: u64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.1} GB", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.0} MB", f / 1e6)
    } else {
        format!("{:.0} KB", f / 1e3)
    }
}
