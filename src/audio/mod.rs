//! Native audio playback (symphonia → rubato → cpal), carried over unchanged
//! from the Tauri app. The engine runs on its own thread; we talk to it with
//! [`Cmd`]s and receive [`AudioEvent`]s on an async channel the UI awaits.

mod engine;
pub mod eq;
mod output;
mod source;
pub use engine::decode_mid_side;
pub use source::{Recent, recent};

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};

pub use engine::{AudioEvent, StreamFormat};
pub use output::DeviceInfo;

static LEVELS: std::sync::OnceLock<Arc<output::Shared>> = std::sync::OnceLock::new();

/// Loudness in four bands (bass → treble) of what's playing right now, raw RMS.
pub fn levels() -> [f32; 4] {
    use std::sync::atomic::Ordering;
    LEVELS.get().map(|s| std::array::from_fn(|i| f32::from_bits(s.levels[i].load(Ordering::Relaxed)))).unwrap_or_default()
}

/// Output devices (can be slow on ALSA: call off the UI thread).
pub fn devices() -> Vec<DeviceInfo> {
    output::list_devices()
}
use engine::{Cmd, Engine};

#[derive(Clone)]
pub struct Audio {
    tx: Sender<Cmd>,
    shared: Arc<output::Shared>,
}

impl Audio {
    /// Starts the engine thread. Events arrive on the returned receiver.
    pub fn start() -> (Self, UnboundedReceiver<AudioEvent>) {
        let (ev_tx, ev_rx) = unbounded();
        let (tx, rx) = channel();
        let sink: engine::EventSink = Box::new(move |ev| {
            let _ = ev_tx.unbounded_send(ev);
        });
        let shared = Arc::new(output::Shared::new());
        let _ = LEVELS.set(shared.clone());
        Engine::spawn(sink, tx.clone(), rx, shared.clone());
        (Self { tx, shared }, ev_rx)
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn load(&self, id: &str, url: String, ext: Option<String>, start: f64, autoplay: bool) {
        self.send(Cmd::Load { id: id.to_string(), url, ext, start, autoplay });
    }
    /// Opens the next song ahead of time; `fade` lets it crossfade in.
    pub fn preload(&self, id: &str, url: String, ext: Option<String>, fade: bool) {
        self.send(Cmd::Preload { id: id.to_string(), url, ext, fade });
    }
    /// Crossfade length in seconds (0 = off: plain gapless).
    pub fn crossfade(&self, secs: f64) {
        self.send(Cmd::Crossfade(secs));
    }
    /// Equalizer settings, applied in the output callback straight away.
    pub fn equalizer(&self, on: bool, gains: &[f32]) {
        use std::sync::atomic::Ordering;
        for (i, slot) in self.shared.eq_gains.iter().enumerate() {
            slot.store(gains.get(i).copied().unwrap_or(0.).to_bits(), Ordering::Relaxed);
        }
        self.shared.eq_on.store(on, Ordering::Relaxed);
        self.shared.eq_gen.fetch_add(1, Ordering::Release);
    }
    pub fn clear_preload(&self) {
        self.send(Cmd::ClearPreload);
    }
    pub fn play(&self) {
        self.send(Cmd::Play);
    }
    pub fn pause(&self) {
        self.send(Cmd::Pause);
    }
    pub fn seek(&self, pos: f64) {
        self.send(Cmd::Seek(pos));
    }
    /// Output gain 0..1 (already curved by the caller).
    pub fn volume(&self, v: f32) {
        self.send(Cmd::Volume(v));
    }
    /// Playback speed; pitch follows speed, like a turntable.
    pub fn speed(&self, s: f64) {
        self.send(Cmd::Speed(s));
    }
    pub fn set_device(&self, id: Option<String>) {
        self.send(Cmd::SetDevice(id.filter(|s| !s.is_empty())));
    }
    pub fn stop(&self) {
        self.send(Cmd::Stop);
    }
}
