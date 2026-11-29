//! A `MediaSource` backed by a progressive HTTP download (or a local file,
//! for offline copies: `file://` URLs).
//!
//! The file is fetched sequentially on a background thread into memory.
//! Reads block until the requested bytes have arrived, so decoding can start
//! immediately and seeking anywhere already downloaded is instant. Live
//! streams (no length, e.g. internet radio) only keep a window of recent
//! bytes, so memory stays flat however long they play.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

use symphonia::core::io::MediaSource;

fn client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(None::<Duration>)
            .user_agent("Resonance/0.1")
            .build()
            .expect("http client")
    })
}

/// Bytes kept in memory; `base` is the stream offset of `bytes[0]` (non-zero
/// only for live streams, which drop what has been played).
struct Buf {
    bytes: Vec<u8>,
    base: u64,
}

/// Live streams: keep at most this much already-read data behind the reader.
const LIVE_KEEP: u64 = 1 << 20;

struct Inner {
    data: Mutex<Buf>,
    cv: Condvar,
    done: AtomicBool,
    cancel: AtomicBool,
    error: Mutex<Option<String>>,
    /// The length is known: the whole file is kept (not a live stream).
    sized: bool,
}

/// Download progress, shared with the engine so it can report the exact
/// bitrate of what the server actually sent once the transfer completes.
#[derive(Clone)]
pub struct Progress(Arc<Inner>);

impl Progress {
    pub fn bytes(&self) -> u64 {
        self.0.data.lock().map(|d| d.base + d.bytes.len() as u64).unwrap_or(0)
    }
    pub fn done(&self) -> bool {
        self.0.done.load(Ordering::Acquire) && self.0.error.lock().map(|e| e.is_none()).unwrap_or(false)
    }
    /// A copy of the whole file once it has fully arrived (not for live streams).
    fn snapshot(&self) -> Option<Vec<u8>> {
        if !self.done() || self.0.cancel.load(Ordering::Relaxed) {
            return None;
        }
        let d = self.0.data.lock().ok()?;
        (d.base == 0 && !d.bytes.is_empty()).then(|| d.bytes.clone())
    }
}

/// The songs the engine has open, so other parts of the app (the lyrics word
/// timing) can read a song's audio without downloading it again. Weak: the
/// bytes go away with the engine's track, as before.
static RECENT: Mutex<Vec<(String, Weak<Inner>)>> = Mutex::new(Vec::new());
const RECENT_KEEP: usize = 4;

pub fn remember(id: &str, p: &Progress) {
    let Ok(mut r) = RECENT.lock() else { return };
    r.retain(|(i, w)| i != id && w.strong_count() > 0);
    r.push((id.to_string(), Arc::downgrade(&p.0)));
    let extra = r.len().saturating_sub(RECENT_KEEP);
    r.drain(..extra);
}

/// What the engine has of a song's file.
pub enum Recent {
    /// the whole file
    Ready(Vec<u8>),
    /// still arriving: worth waiting for
    Downloading,
    /// not open, or streamed without a known length (bytes aren't kept)
    Unavailable,
}

pub fn recent(id: &str) -> Recent {
    let Some(inner) = RECENT.lock().ok().and_then(|r| r.iter().rev().find(|(i, _)| i == id).and_then(|(_, w)| w.upgrade())) else {
        return Recent::Unavailable;
    };
    if !inner.sized || inner.cancel.load(Ordering::Relaxed) || inner.error.lock().map(|e| e.is_some()).unwrap_or(true) {
        return Recent::Unavailable;
    }
    match Progress(inner).snapshot() {
        Some(b) => Recent::Ready(b),
        None => Recent::Downloading,
    }
}

pub struct HttpSource {
    inner: Arc<Inner>,
    pos: u64,
    len: Option<u64>,
}

impl HttpSource {
    pub fn len(&self) -> Option<u64> {
        self.len
    }

    /// Starts the request and returns once response headers have arrived.
    /// Also returns the response content type, which helps format probing.
    pub fn open(url: &str) -> Result<(Self, Option<String>, Progress), String> {
        if let Some(path) = url.strip_prefix("file://") {
            return Self::open_file(path);
        }
        let resp = client().get(url).send().map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let ctype = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(|s| s.to_ascii_lowercase());
        // Subsonic reports errors as JSON/XML bodies with status 200.
        if let Some(ct) = &ctype {
            if ct.contains("json") || ct.contains("xml") || ct.starts_with("text/") {
                let body = resp.text().unwrap_or_default();
                return Err(format!("server error: {}", body.chars().take(240).collect::<String>()));
            }
        }
        let len = resp.content_length();
        let inner = Arc::new(Inner {
            data: Mutex::new(Buf { bytes: Vec::with_capacity(len.unwrap_or(0).min(256 << 20) as usize), base: 0 }),
            cv: Condvar::new(),
            done: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            error: Mutex::new(None),
            sized: len.is_some(),
        });
        let w = inner.clone();
        std::thread::Builder::new()
            .name("audio-fetch".into())
            .spawn(move || {
                let mut resp = resp;
                let mut buf = vec![0u8; 128 * 1024];
                loop {
                    if w.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    match resp.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            w.data.lock().unwrap().bytes.extend_from_slice(&buf[..n]);
                            w.cv.notify_all();
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            *w.error.lock().unwrap() = Some(e.to_string());
                            break;
                        }
                    }
                }
                w.done.store(true, Ordering::Release);
                w.cv.notify_all();
            })
            .map_err(|e| e.to_string())?;
        let progress = Progress(inner.clone());
        Ok((HttpSource { inner, pos: 0, len }, ctype, progress))
    }

    /// An offline copy on disk: read straight into memory on a thread.
    fn open_file(path: &str) -> Result<(Self, Option<String>, Progress), String> {
        let path = urlencoding::decode(path).map(|p| p.into_owned()).unwrap_or_else(|_| path.to_string());
        let mut file = std::fs::File::open(&path).map_err(|e| format!("can't open {path}: {e}"))?;
        let len = file.metadata().ok().map(|m| m.len());
        let inner = Arc::new(Inner {
            data: Mutex::new(Buf { bytes: Vec::with_capacity(len.unwrap_or(0) as usize), base: 0 }),
            cv: Condvar::new(),
            done: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            error: Mutex::new(None),
            sized: len.is_some(),
        });
        let w = inner.clone();
        std::thread::Builder::new()
            .name("audio-file".into())
            .spawn(move || {
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    if w.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    match file.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            w.data.lock().unwrap().bytes.extend_from_slice(&buf[..n]);
                            w.cv.notify_all();
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            *w.error.lock().unwrap() = Some(e.to_string());
                            break;
                        }
                    }
                }
                w.done.store(true, Ordering::Release);
                w.cv.notify_all();
            })
            .map_err(|e| e.to_string())?;
        let progress = Progress(inner.clone());
        Ok((HttpSource { inner, pos: 0, len }, None, progress))
    }
}

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut data = self.inner.data.lock().unwrap();
        loop {
            let have = data.base + data.bytes.len() as u64;
            if self.pos < data.base {
                return Err(io::Error::other("position already dropped from a live stream"));
            }
            if self.pos < have {
                let start = (self.pos - data.base) as usize;
                let n = out.len().min((have - self.pos) as usize);
                out[..n].copy_from_slice(&data.bytes[start..start + n]);
                self.pos += n as u64;
                // live streams: forget what's been played, keeping a little behind
                if self.len.is_none() && self.pos - data.base > 2 * LIVE_KEEP {
                    let drop = (self.pos - data.base - LIVE_KEEP) as usize;
                    data.bytes.drain(..drop);
                    data.base += drop as u64;
                }
                return Ok(n);
            }
            if self.inner.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            if self.inner.done.load(Ordering::Acquire) {
                if let Some(e) = self.inner.error.lock().unwrap().clone() {
                    return Err(io::Error::other(e));
                }
                return Ok(0); // end of file
            }
            data = self.inner.cv.wait_timeout(data, Duration::from_millis(250)).unwrap().0;
        }
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => {
                let len = match self.len {
                    Some(l) => l,
                    None if self.inner.done.load(Ordering::Acquire) => {
                        let d = self.inner.data.lock().unwrap();
                        d.base + d.bytes.len() as u64
                    }
                    None => return Err(io::Error::new(io::ErrorKind::Unsupported, "unknown length")),
                };
                len as i64 + d
            }
        };
        if target < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = target as u64;
        Ok(self.pos)
    }
}

impl MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        self.len.is_some()
    }
    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

impl Drop for HttpSource {
    fn drop(&mut self) {
        self.inner.cancel.store(true, Ordering::Relaxed);
        self.inner.cv.notify_all();
    }
}
