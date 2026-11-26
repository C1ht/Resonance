//! 30-second previews (for recommendations and search results in playlists).
//! A second audio engine plays a clip from about a third of the way in, fading
//! in and out. The main player pauses meanwhile and resumes afterwards; if the
//! main player starts playing, the preview stops.

use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, Task};

use crate::api::Song;
use crate::audio::{Audio, AudioEvent};
use crate::player::PlayerEvent;
use crate::state;

const LENGTH: f32 = 30.;
const FADE_IN: f32 = 0.6;
const FADE_OUT: f32 = 0.9;

pub struct Preview {
    audio: Option<Audio>,
    pub song: Option<String>,
    pub loading: bool,
    started: Option<Instant>,
    resume_main: bool,
    ticker: Option<Task<()>>,
    events: Option<Task<()>>,
}

impl Preview {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let preview = cx.new(|_| Preview { audio: None, song: None, loading: false, started: None, resume_main: false, ticker: None, events: None });
        // real playback takes over: stop previewing (without resuming anything)
        let player = state::player(cx);
        let weak = preview.downgrade();
        cx.subscribe(&player, move |player, ev: &PlayerEvent, cx| {
            if matches!(ev, PlayerEvent::State) && player.read(cx).playing {
                let _ = weak.update(cx, |p, cx| {
                    if p.song.is_some() {
                        p.stop(false, cx);
                    }
                });
            }
        })
        .detach();
        preview
    }

    /// 0..1 through the clip.
    pub fn progress(&self) -> f32 {
        self.started.map(|t| (t.elapsed().as_secs_f32() / LENGTH).min(1.)).unwrap_or(0.)
    }

    pub fn toggle(&mut self, song: &Song, cx: &mut Context<Self>) {
        if self.song.as_deref() == Some(song.id.as_str()) {
            self.stop(true, cx);
        } else {
            self.start(song, cx);
        }
    }

    fn ensure_audio(&mut self, cx: &mut Context<Self>) -> Audio {
        if let Some(a) = &self.audio {
            return a.clone();
        }
        let (audio, mut rx) = Audio::start();
        self.events = Some(cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let _ = this.update(cx, |p, cx| p.on_audio(ev, cx));
            }
        }));
        self.audio = Some(audio.clone());
        audio
    }

    pub fn start(&mut self, song: &Song, cx: &mut Context<Self>) {
        let Some(client) = state::client(cx) else { return };
        let audio = self.ensure_audio(cx);
        if self.song.is_none() {
            // pause the main player, remembering to resume it afterwards
            let player = state::player(cx);
            let playing = player.read(cx).playing;
            self.resume_main = playing;
            if playing {
                player.update(cx, |p, cx| p.pause(cx));
            }
        }
        let dur = song.dur();
        let start = if dur > 45. { (dur * 0.35).min(dur - LENGTH as f64 - 2.) } else { 0. };
        audio.volume(0.);
        audio.load(&song.id, client.stream_url(&song.id), song.suffix.clone(), start, true);
        self.song = Some(song.id.clone());
        self.loading = true;
        self.started = None;
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                let alive = this.update(cx, |p, cx| p.tick(cx)).unwrap_or(false);
                if !alive {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// Fades and progress; returns false once the preview is over.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.song.is_none() {
            return false;
        }
        let gain = {
            let v = state::player(cx).read(cx).volume;
            v * v
        };
        if let (Some(t), Some(a)) = (self.started, &self.audio) {
            let e = t.elapsed().as_secs_f32();
            if e >= LENGTH {
                self.stop(true, cx);
                return false;
            }
            let k = (e / FADE_IN).min(1.).min(((LENGTH - e) / FADE_OUT).max(0.));
            a.volume(gain * k * k);
        }
        cx.notify();
        true
    }

    fn on_audio(&mut self, ev: AudioEvent, cx: &mut Context<Self>) {
        match ev {
            AudioEvent::Time { id, .. } | AudioEvent::Loaded { id, .. } if Some(&id) == self.song.as_ref() => {
                if self.started.is_none() {
                    #[cfg(debug_assertions)]
                    eprintln!("[preview] playing {id}");
                    self.started = Some(Instant::now());
                    self.loading = false;
                    cx.notify();
                }
            }
            AudioEvent::Error { id, message, .. } if Some(&id) == self.song.as_ref() => {
                eprintln!("[preview] {message}");
                self.stop(true, cx);
                state::toast("Couldn't play the preview", cx);
            }
            AudioEvent::Ended { id } if Some(&id) == self.song.as_ref() => self.stop(true, cx),
            _ => {}
        }
    }

    pub fn stop(&mut self, resume: bool, cx: &mut Context<Self>) {
        if let Some(a) = &self.audio {
            a.stop();
        }
        self.song = None;
        self.started = None;
        self.loading = false;
        self.ticker = None;
        if resume && std::mem::take(&mut self.resume_main) {
            state::player(cx).update(cx, |p, cx| p.play(cx));
        }
        self.resume_main = false;
        cx.notify();
    }
}

pub fn preview(cx: &App) -> Entity<Preview> {
    cx.global::<state::AppState>().preview.clone().expect("preview engine")
}
