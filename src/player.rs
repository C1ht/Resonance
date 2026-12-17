//! The player model: queue, transport state, and the glue between the audio
//! engine, OS media controls, scrobbling and the saved queue.
//!
//! Views observe the entity for time ticks (`cx.notify`) and subscribe to
//! [`PlayerEvent`] for the rarer "what's playing changed" moments, so pages
//! don't re-render ten times a second.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, EventEmitter};
use rand::seq::SliceRandom;

use crate::api::{Client, RadioStation, Song};
use crate::audio::{Audio, AudioEvent, StreamFormat};
use crate::config::{self, ReplayGain, SavedQueue, Settings};
use crate::media::{Control, Media};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Debug)]
pub enum PlayerEvent {
    /// The current song (or the queue) changed.
    Track,
    /// Play/pause changed.
    State,
}

/// When the sleep timer stops playback.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sleep {
    At(Instant),
    /// after the current song
    EndOfSong,
}

/// The sleep timer fades out over this many seconds before pausing.
const SLEEP_FADE: f32 = 8.0;

pub struct Player {
    audio: Audio,
    media: Media,
    /// Cover art id → local `file://` copy for MPRIS (None while it's being fetched / if it failed).
    media_art: Option<(String, Option<String>)>,
    client: Option<Arc<Client>>,

    pub queue: Vec<Song>,
    pub index: Option<usize>,
    pub source: Option<String>,
    pub playing: bool,
    pub buffering: bool,
    pub position: f64,
    position_at: Instant,
    pub duration: f64,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    unshuffled: Option<Vec<Song>>,

    loaded: Option<String>,
    loaded_song: Option<Song>,
    /// Highest position reached in the loaded song (how much was actually heard).
    max_pos: f64,
    /// The song that just finished or was skipped: (song, seconds heard, duration).
    pub last_played: Option<(Song, f64, f64)>,
    /// The station feeding this queue, if any (see `stations`).
    pub station: Option<String>,
    preloaded: Option<String>,
    scrobbled: bool,
    dirty_since: Option<Instant>,
    /// Playback settings (quality, gapless, ReplayGain, speed, scrobbling…), kept in memory.
    pub settings: Settings,
    /// What the server actually delivered for the current song.
    pub stream: Option<StreamFormat>,
    /// Internet radio, when that's what's playing (the queue is left alone).
    pub radio: Option<RadioStation>,
    /// Unix seconds when the current song started (for scrobbles).
    started_at: u64,
    last_sync: Option<Instant>,
    pub sleep: Option<Sleep>,
    /// volume multiplier while the sleep timer fades out (1 otherwise)
    sleep_fade: f32,
    sleep_task: Option<gpui::Task<()>>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl EventEmitter<PlayerEvent> for Player {}

impl Player {
    pub fn new(cx: &mut App, volume: f32) -> Entity<Self> {
        let (audio, mut audio_rx) = Audio::start();
        let (media, mut media_rx) = Media::start();
        let settings: Settings = config::load("settings.json");
        audio.volume(volume * volume);
        audio.speed(settings.speed);
        audio.crossfade(settings.crossfade as f64);
        audio.equalizer(settings.eq_enabled, &settings.eq_gains);
        if !settings.output_device.is_empty() {
            audio.set_device(Some(settings.output_device.clone()));
        }
        let player = cx.new(|_| Player {
            audio,
            media,
            media_art: None,
            client: None,
            queue: Vec::new(),
            index: None,
            source: None,
            playing: false,
            buffering: false,
            position: 0.0,
            position_at: Instant::now(),
            duration: 0.0,
            volume,
            muted: false,
            shuffle: false,
            repeat: Repeat::Off,
            unshuffled: None,
            loaded: None,
            loaded_song: None,
            max_pos: 0.0,
            last_played: None,
            station: None,
            preloaded: None,
            scrobbled: false,
            dirty_since: None,
            settings,
            stream: None,
            radio: None,
            started_at: 0,
            last_sync: None,
            sleep: None,
            sleep_fade: 1.,
            sleep_task: None,
        });

        // engine events
        let weak = player.downgrade();
        cx.spawn(async move |cx| {
            while let Some(ev) = audio_rx.next().await {
                if weak.update(cx, |p, cx| p.on_audio(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        // media keys / MPRIS
        let weak = player.downgrade();
        cx.spawn(async move |cx| {
            while let Some(ctl) = media_rx.next().await {
                if weak.update(cx, |p, cx| p.on_control(ctl, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        // save the queue now and then (cheap, off the UI thread's hot path)
        let weak = player.downgrade();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if weak.update(cx, |p, _| p.save_if_dirty()).is_err() {
                    break;
                }
            }
        })
        .detach();

        player
    }

    pub fn set_client(&mut self, client: Option<Arc<Client>>, cx: &mut Context<Self>) {
        if let Some(c) = &client {
            crate::offline::load(&c.server.id);
        }
        let changed = self.client.as_ref().map(|c| c.server.id.clone()) != client.as_ref().map(|c| c.server.id.clone());
        self.client = client;
        if changed {
            self.stop(cx);
            self.restore(cx);
        }
    }

    pub fn current(&self) -> Option<&Song> {
        self.index.and_then(|i| self.queue.get(i))
    }

    /// Re-reads settings.json and applies speed, output device and gain.
    pub fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.settings, config::load("settings.json"));
        if (old.speed - self.settings.speed).abs() > 1e-6 {
            self.audio.speed(self.settings.speed);
        }
        if old.output_device != self.settings.output_device {
            self.audio.set_device(Some(self.settings.output_device.clone()));
        }
        if old.gapless && !self.settings.gapless && self.settings.crossfade < 0.5 && self.preloaded.take().is_some() {
            self.audio.clear_preload();
        }
        if old.crossfade != self.settings.crossfade {
            self.audio.crossfade(self.settings.crossfade as f64);
            // the preloaded song was opened with the old fade decision
            if self.preloaded.take().is_some() {
                self.audio.clear_preload();
            }
        }
        if old.eq_enabled != self.settings.eq_enabled || old.eq_gains != self.settings.eq_gains {
            self.audio.equalizer(self.settings.eq_enabled, &self.settings.eq_gains);
        }
        self.apply_gain();
        cx.notify();
    }

    /// Output gain: perceptual volume curve × ReplayGain (peak-limited).
    fn gain(&self) -> f32 {
        if self.muted {
            return 0.;
        }
        let base = self.volume * self.volume * self.sleep_fade * self.sleep_fade;
        let rg = match (self.settings.replay_gain, self.current().and_then(|s| s.replay_gain.as_ref())) {
            (ReplayGain::Off, _) | (_, None) => return base,
            (_, Some(r)) => r,
        };
        let (g, peak) = match self.settings.replay_gain {
            ReplayGain::Album => (rg.album_gain.or(rg.track_gain), rg.album_peak.or(rg.track_peak)),
            _ => (rg.track_gain.or(rg.album_gain), rg.track_peak.or(rg.album_peak)),
        };
        let Some(g) = g else { return base };
        let mut factor = 10f32.powf((g + self.settings.replay_gain_preamp) / 20.);
        if let Some(p) = peak.filter(|p| *p > 0.) {
            factor = factor.min(1. / p); // never clip
        }
        base * factor
    }

    fn apply_gain(&self) {
        self.audio.volume(self.gain());
    }

    /// Live equalizer change (while dragging); `save` writes it to settings.json.
    pub fn set_equalizer(&mut self, on: bool, gains: [f32; 10], save: bool, cx: &mut Context<Self>) {
        self.settings.eq_enabled = on;
        self.settings.eq_gains = gains;
        self.audio.equalizer(on, &gains);
        if save {
            config::update_settings(|s| {
                s.eq_enabled = on;
                s.eq_gains = gains;
            });
        }
        cx.notify();
    }

    /// Starts, changes or cancels (`None`) the sleep timer.
    pub fn set_sleep(&mut self, sleep: Option<Sleep>, cx: &mut Context<Self>) {
        self.sleep = sleep;
        self.sleep_task = None;
        if self.sleep_fade != 1. {
            self.sleep_fade = 1.;
            self.apply_gain();
        }
        // stopping after this song: don't open the next one for gapless/crossfade
        if sleep == Some(Sleep::EndOfSong) && self.preloaded.take().is_some() {
            self.audio.clear_preload();
        }
        if let Some(Sleep::At(until)) = sleep {
            self.sleep_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    let done = this
                        .update(cx, |p, cx| {
                            if p.sleep != Some(Sleep::At(until)) {
                                return true;
                            }
                            let left = until.saturating_duration_since(Instant::now()).as_secs_f32();
                            // fade out over the last seconds, then pause and restore the volume
                            let fade = (left / SLEEP_FADE).clamp(0., 1.);
                            if (fade - p.sleep_fade).abs() > 0.004 {
                                p.sleep_fade = fade;
                                p.apply_gain();
                            }
                            if left <= 0. {
                                p.pause(cx);
                                p.sleep = None;
                                p.sleep_fade = 1.;
                                // the pause fades to silence first, so this doesn't blip
                                let audio = p.audio.clone();
                                let gain = p.gain();
                                cx.spawn(async move |_, cx| {
                                    cx.background_executor().timer(Duration::from_millis(120)).await;
                                    audio.volume(gain);
                                })
                                .detach();
                                cx.notify();
                                return true;
                            }
                            cx.notify(); // countdown
                            false
                        })
                        .unwrap_or(true);
                    if done {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    /// Seconds until the sleep timer stops playback (timed mode only).
    pub fn sleep_left(&self) -> Option<f32> {
        match self.sleep? {
            Sleep::At(t) => Some(t.saturating_duration_since(Instant::now()).as_secs_f32()),
            Sleep::EndOfSong => None,
        }
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.apply_gain();
        cx.notify();
    }

    pub fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        let speed = (speed * 20.).round() / 20.;
        let speed = speed.clamp(0.5, 2.);
        self.position = self.live_position();
        self.position_at = Instant::now();
        self.settings.speed = speed;
        self.audio.speed(speed);
        config::update_settings(|s| s.speed = speed);
        cx.notify();
    }

    pub fn set_output_device(&mut self, id: String, cx: &mut Context<Self>) {
        self.settings.output_device = id.clone();
        self.audio.set_device(Some(id.clone()));
        config::update_settings(|s| s.output_device = id);
        cx.notify();
    }

    /// Plays an internet radio station (the queue stays as it was).
    pub fn play_radio(&mut self, station: RadioStation, cx: &mut Context<Self>) {
        self.note_outgoing();
        let id = format!("radio:{}", station.id);
        self.loaded = Some(id.clone());
        self.preloaded = None;
        self.stream = None;
        self.position = 0.;
        self.duration = 0.;
        self.buffering = true;
        self.audio.volume(if self.muted { 0. } else { self.volume * self.volume });
        self.audio.load(&id, station.stream_url.clone(), None, 0., true);
        self.radio = Some(station);
        self.push_media(cx);
        cx.emit(PlayerEvent::Track);
        cx.notify();
    }

    fn stream_source(&self, song: &Song, client: &Client) -> (String, Option<String>) {
        // a downloaded copy plays from disk (no network needed)
        if let Some(local) = crate::offline::local(&song.id) {
            return local;
        }
        let s = &self.settings;
        let url = client.stream_url_with(&song.id, s.max_bitrate, &s.format);
        let ext = if s.format.is_empty() || s.format == "raw" { song.suffix.clone() } else { Some(s.format.clone()) };
        (url, ext)
    }

    /// Server "now playing" + direct scrobbler, off the UI thread.
    fn announce(&mut self, song: &Song, cx: &mut Context<Self>) {
        self.started_at = now_secs();
        if self.settings.notifications {
            crate::notify::song_changed(song, self.client.clone(), cx);
        }
        let server = self.settings.scrobble.then(|| self.client.clone()).flatten();
        let s = song.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some(c) = server {
                    let _ = c.scrobble(&s.id, false);
                }
                crate::scrobbler::now_playing(&s);
            })
            .detach();
    }

    /// Position, extrapolated between the engine's 10 Hz ticks so progress
    /// bars move smoothly at any frame rate.
    pub fn live_position(&self) -> f64 {
        if self.radio.is_some() {
            return 0.;
        }
        if self.playing && !self.buffering {
            (self.position + self.position_at.elapsed().as_secs_f64() * self.settings.speed).min(self.duration.max(self.position))
        } else {
            self.position
        }
    }

    // ---- queue -------------------------------------------------------------

    pub fn play_songs(&mut self, songs: Vec<Song>, start: usize, source: Option<String>, shuffle: bool, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        let start = start.min(songs.len() - 1);
        self.source = source;
        self.radio = None;
        self.station = None; // stations set this again right after
        if shuffle || self.shuffle {
            self.unshuffled = Some(songs.clone());
            let mut rest = songs;
            let first = if shuffle && start == 0 { None } else { Some(rest.remove(start)) };
            rest.shuffle(&mut rand::thread_rng());
            if let Some(f) = first {
                rest.insert(0, f);
            }
            self.queue = rest;
            self.shuffle = true;
        } else {
            self.unshuffled = None;
            self.queue = songs;
        }
        let index = if shuffle || self.shuffle { 0 } else { start };
        self.jump(index, cx);
    }

    /// Appends without changing what's playing (stations topping themselves up).
    pub fn extend_queue(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        if let Some(u) = self.unshuffled.as_mut() {
            u.extend(songs.iter().cloned());
        }
        self.queue.extend(songs);
        self.after_queue_edit(cx);
    }

    /// Remembers how much of the outgoing song was heard.
    fn note_outgoing(&mut self) {
        if let Some(prev) = self.loaded_song.take() {
            self.last_played = Some((prev, self.max_pos, self.duration));
        }
        self.max_pos = 0.0;
    }

    pub fn play_next(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        let Some(i) = self.index else { return self.play_songs(songs, 0, None, false, cx) };
        let at = i + 1;
        for (k, s) in songs.into_iter().enumerate() {
            self.queue.insert(at + k, s);
        }
        self.after_queue_edit(cx);
    }

    pub fn add_to_queue(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        if self.index.is_none() {
            return self.play_songs(songs, 0, None, false, cx);
        }
        self.queue.extend(songs);
        self.after_queue_edit(cx);
    }

    pub fn remove_at(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.queue.len() {
            return;
        }
        let cur = self.index;
        self.queue.remove(i);
        match cur {
            Some(c) if i < c => self.index = Some(c - 1),
            Some(c) if i == c => {
                if self.queue.is_empty() {
                    return self.stop(cx);
                }
                self.index = Some(c.min(self.queue.len() - 1));
                self.load(self.playing, 0.0, cx);
            }
            _ => {}
        }
        self.after_queue_edit(cx);
    }

    /// Moves the song at `from` so it lands before the one currently at `to`.
    pub fn move_item(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from >= self.queue.len() || from == to || from + 1 == to {
            return;
        }
        let cur = self.index;
        let song = self.queue.remove(from);
        let to = if to > from { to - 1 } else { to }.min(self.queue.len());
        self.queue.insert(to, song);
        // keep pointing at the same song
        self.index = cur.map(|c| {
            if c == from {
                to
            } else {
                let mut c = c;
                if from < c {
                    c -= 1;
                }
                if to <= c {
                    c += 1;
                }
                c
            }
        });
        self.after_queue_edit(cx);
    }

    /// Removes everything after the current song.
    /// Drops everything after the current song; returns what was dropped (for Undo).
    pub fn clear_upcoming(&mut self, cx: &mut Context<Self>) -> Vec<Song> {
        let Some(i) = self.index else { return vec![] };
        let removed = self.queue.split_off((i + 1).min(self.queue.len()));
        self.station = None;
        self.after_queue_edit(cx);
        removed
    }

    /// Undo for `clear_upcoming`: puts the songs back after the current one,
    /// as long as the same song is still playing.
    pub fn restore_upcoming(&mut self, current: &str, songs: Vec<Song>, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.index.filter(|&i| self.queue.get(i).is_some_and(|s| s.id == current)) else { return false };
        let tail = self.queue.split_off(i + 1);
        self.queue.extend(songs);
        self.queue.extend(tail);
        self.after_queue_edit(cx);
        true
    }

    /// Undo for removing one song: puts it back at `i` (or the end).
    pub fn reinsert(&mut self, i: usize, song: Song, cx: &mut Context<Self>) {
        let i = i.min(self.queue.len());
        if let Some(c) = self.index.filter(|&c| i <= c) {
            self.index = Some(c + 1);
        }
        self.queue.insert(i, song);
        self.after_queue_edit(cx);
    }

    fn after_queue_edit(&mut self, cx: &mut Context<Self>) {
        // the preloaded next song may no longer be next
        if self.preloaded.is_some() && self.upcoming().map(|s| s.id.clone()) != self.preloaded {
            self.audio.clear_preload();
            self.preloaded = None;
        }
        self.mark_dirty();
        cx.emit(PlayerEvent::Track);
        cx.notify();
    }

    pub fn jump(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.queue.len() {
            return;
        }
        self.index = Some(index);
        self.load(true, 0.0, cx);
    }

    fn upcoming(&self) -> Option<&Song> {
        let i = self.index?;
        if self.repeat == Repeat::One {
            return None;
        }
        match self.queue.get(i + 1) {
            Some(s) => Some(s),
            None if self.repeat == Repeat::All => self.queue.first(),
            None => None,
        }
    }

    // ---- transport -----------------------------------------------------------

    fn load(&mut self, autoplay: bool, start: f64, cx: &mut Context<Self>) {
        let (Some(song), Some(client)) = (self.current().cloned(), self.client.clone()) else { return };
        self.note_outgoing();
        self.loaded_song = Some(song.clone());
        self.loaded = Some(song.id.clone());
        self.preloaded = None;
        self.position = start;
        self.position_at = Instant::now();
        self.duration = song.dur();
        self.buffering = autoplay;
        self.scrobbled = false;
        self.radio = None;
        self.stream = None;
        let (url, ext) = self.stream_source(&song, &client);
        self.apply_gain();
        self.audio.load(&song.id, url, ext, start, autoplay);
        if autoplay {
            self.announce(&song, cx);
        }
        self.mark_dirty();
        self.push_media(cx);
        cx.emit(PlayerEvent::Track);
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.playing { self.pause(cx) } else { self.play(cx) }
    }

    pub fn play(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.radio.clone() {
            if self.loaded.as_deref() == Some(format!("radio:{}", r.id).as_str()) {
                self.audio.play();
            } else {
                self.play_radio(r, cx);
            }
            return;
        }
        if self.current().is_none() {
            return;
        }
        if self.loaded.as_deref() != self.current().map(|s| s.id.as_str()) {
            let pos = self.position;
            return self.load(true, pos, cx);
        }
        self.audio.play();
    }

    pub fn pause(&mut self, _cx: &mut Context<Self>) {
        self.audio.pause();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.audio.stop();
        self.loaded = None;
        self.preloaded = None;
        self.playing = false;
        self.position = 0.0;
        self.push_media(cx);
        cx.emit(PlayerEvent::State);
        cx.notify();
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        if self.radio.is_some() {
            return;
        }
        let Some(i) = self.index else { return };
        if i + 1 < self.queue.len() {
            self.jump(i + 1, cx);
        } else if self.repeat == Repeat::All && !self.queue.is_empty() {
            self.jump(0, cx);
        }
    }

    pub fn prev(&mut self, cx: &mut Context<Self>) {
        if self.radio.is_some() {
            return;
        }
        let Some(i) = self.index else { return };
        if self.live_position() > 3.0 || i == 0 {
            self.seek(0.0, cx);
        } else {
            self.jump(i - 1, cx);
        }
    }

    pub fn seek(&mut self, pos: f64, cx: &mut Context<Self>) {
        if self.radio.is_some() {
            return; // live streams can't seek
        }
        let pos = pos.clamp(0.0, self.duration.max(0.0));
        self.position = pos;
        self.position_at = Instant::now();
        if self.loaded.as_deref() == self.current().map(|s| s.id.as_str()) {
            self.audio.seek(pos);
        }
        self.push_media(cx);
        cx.notify();
    }

    pub fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.volume = v.clamp(0.0, 1.0);
        self.muted = false;
        if self.radio.is_some() {
            self.audio.volume(self.volume * self.volume);
        } else {
            self.apply_gain();
        }
        let mut s: config::Settings = config::load("settings.json");
        s.volume = self.volume;
        config::save("settings.json", &s);
        cx.notify();
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.index else {
            self.shuffle = !self.shuffle;
            return cx.notify();
        };
        let cur = self.queue[i].clone();
        if self.shuffle {
            // restore the original order, keeping the current song playing
            if let Some(orig) = self.unshuffled.take() {
                self.queue = orig;
                self.index = self.queue.iter().position(|s| s.id == cur.id).or(Some(0));
            }
            self.shuffle = false;
        } else {
            self.unshuffled = Some(self.queue.clone());
            let mut rest: Vec<Song> = self.queue.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, s)| s.clone()).collect();
            rest.shuffle(&mut rand::thread_rng());
            rest.insert(0, cur);
            self.queue = rest;
            self.index = Some(0);
            self.shuffle = true;
        }
        self.after_queue_edit(cx);
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        self.repeat = match self.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
        self.after_queue_edit(cx);
    }

    // ---- engine & media events ---------------------------------------------

    fn on_audio(&mut self, ev: AudioEvent, cx: &mut Context<Self>) {
        match ev {
            AudioEvent::Loaded { id, dur, format } => {
                if Some(&id) != self.loaded.as_ref() {
                    return;
                }
                self.stream = Some(format);
                if dur > 0.0 {
                    self.duration = dur;
                }
                self.buffering = false;
                self.push_media(cx);
                cx.notify();
            }
            AudioEvent::Time { id, pos, dur } => {
                if Some(&id) != self.loaded.as_ref() {
                    return;
                }
                self.position = pos;
                self.max_pos = self.max_pos.max(pos);
                self.position_at = Instant::now();
                if dur > 0.0 {
                    self.duration = dur;
                }
                self.buffering = false;
                self.maybe_scrobble();
                self.maybe_preload();
                cx.notify();
            }
            AudioEvent::State { playing } => {
                self.playing = playing;
                self.buffering = false;
                self.position_at = Instant::now();
                self.push_media(cx);
                cx.emit(PlayerEvent::State);
                cx.notify();
            }
            AudioEvent::Track { id, dur, format } => {
                // the engine played straight into the preloaded song (gapless)
                let Some(i) = self.index else { return };
                let next = if i + 1 < self.queue.len() { i + 1 } else { 0 };
                if self.queue.get(next).map(|s| &s.id) == Some(&id) {
                    if self.sleep == Some(Sleep::EndOfSong) {
                        // slipped into the next song before the timer was set: stop at its start
                        self.sleep = None;
                        self.audio.pause();
                        self.audio.seek(0.0);
                    }
                    self.note_outgoing();
                    self.loaded_song = Some(self.queue[next].clone());
                    self.index = Some(next);
                    self.loaded = Some(id.clone());
                    self.preloaded = None;
                    self.position = 0.0;
                    self.position_at = Instant::now();
                    self.duration = if dur > 0.0 { dur } else { self.queue[next].dur() };
                    self.scrobbled = false;
                    self.stream = Some(format);
                    let song = self.queue[next].clone();
                    self.apply_gain();
                    self.announce(&song, cx);
                    self.mark_dirty();
                    self.push_media(cx);
                    cx.emit(PlayerEvent::Track);
                    cx.notify();
                }
            }
            AudioEvent::Ended { id } => {
                if Some(&id) != self.loaded.as_ref() {
                    return;
                }
                let i = self.index.unwrap_or(0);
                if self.sleep == Some(Sleep::EndOfSong) {
                    // sleep timer: move on to the next song, but don't play it
                    self.sleep = None;
                    let next = if self.repeat == Repeat::One {
                        Some(i)
                    } else if i + 1 < self.queue.len() {
                        Some(i + 1)
                    } else if self.repeat == Repeat::All {
                        Some(0)
                    } else {
                        None
                    };
                    match next {
                        Some(n) => {
                            self.index = Some(n);
                            self.load(false, 0.0, cx);
                        }
                        None => {
                            self.playing = false;
                            self.position = 0.0;
                            self.loaded = None;
                        }
                    }
                    cx.emit(PlayerEvent::State);
                    return cx.notify();
                }
                if self.repeat == Repeat::One {
                    return self.load(true, 0.0, cx);
                }
                if i + 1 < self.queue.len() || self.repeat == Repeat::All {
                    self.next(cx);
                } else {
                    self.playing = false;
                    self.position = 0.0;
                    self.loaded = None;
                    cx.emit(PlayerEvent::State);
                    cx.notify();
                }
            }
            AudioEvent::Format { id, format } => {
                if Some(&id) == self.loaded.as_ref() {
                    self.stream = Some(format);
                    cx.notify();
                }
            }
            AudioEvent::Error { id, message, .. } => {
                if Some(&id) != self.loaded.as_ref() {
                    return;
                }
                eprintln!("[resonance] playback error: {message}");
                self.buffering = false;
                self.playing = false;
                cx.notify();
            }
        }
    }

    fn on_control(&mut self, c: Control, cx: &mut Context<Self>) {
        match c {
            Control::Play => self.play(cx),
            Control::Pause => self.pause(cx),
            Control::Toggle => self.toggle(cx),
            Control::Next => self.next(cx),
            Control::Previous => self.prev(cx),
            Control::SeekBy(d) => {
                let p = self.live_position() + d;
                self.seek(p, cx)
            }
            Control::SeekTo(p) => self.seek(p, cx),
            Control::Volume(v) => self.set_volume(v as f32, cx),
            Control::Raise => crate::windows::show_main(cx),
        }
    }

    fn maybe_preload(&mut self) {
        let fading = self.settings.crossfade >= 0.5;
        if (!self.settings.gapless && !fading) || self.radio.is_some() || self.sleep == Some(Sleep::EndOfSong) || self.duration - self.position > 30.0
        {
            return;
        }
        let (Some(song), Some(client)) = (self.upcoming().cloned(), self.client.clone()) else { return };
        if self.preloaded.as_ref() == Some(&song.id) || self.loaded.as_ref() == Some(&song.id) {
            return;
        }
        // consecutive tracks of one album stay gapless (live albums, segues)
        let segue = self.current().is_some_and(|c| {
            c.album_id.is_some() && c.album_id == song.album_id && c.disc_number == song.disc_number && c.track.map(|t| t + 1) == song.track
        });
        self.preloaded = Some(song.id.clone());
        let (url, ext) = self.stream_source(&song, &client);
        self.audio.preload(&song.id, url, ext, fading && !segue);
    }

    /// Scrobble once half the song (or 4 minutes) has played.
    fn maybe_scrobble(&mut self) {
        if self.scrobbled || self.duration <= 30.0 {
            return;
        }
        if self.position >= (self.duration / 2.0).min(240.0) {
            self.scrobbled = true;
            if let Some(song) = self.current().cloned() {
                let server = self.settings.scrobble.then(|| self.client.clone()).flatten();
                let started = self.started_at;
                std::thread::spawn(move || {
                    if let Some(c) = server {
                        let _ = c.scrobble(&song.id, true);
                    }
                    crate::scrobbler::listen(&song, started);
                });
            }
        }
    }

    fn push_media(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = &self.radio {
            let name = r.name.clone();
            let playing = self.playing;
            self.media.update(Some(&name), Some("Internet radio"), None, crate::media::logo_url(), 0., playing, 0.);
            return;
        }
        let song = self.current().cloned();
        // the song's cover; the app logo when it has none
        let cover = match song.as_ref().map(|s| s.cover_art.clone()) {
            Some(Some(art)) => self.media_cover(art, cx),
            Some(None) => crate::media::logo_url().map(str::to_string),
            None => None,
        };
        let (playing, pos, dur) = (self.playing, self.live_position(), self.duration);
        self.media.update(
            song.as_ref().map(|s| s.title.as_str()),
            song.as_ref().map(|s| s.artist_name()),
            song.as_ref().and_then(|s| s.album.as_deref()),
            cover.as_deref(),
            dur,
            playing,
            pos,
        );
    }

    /// The MPRIS cover: a local file (widgets load `file://` reliably, and the server URL
    /// carries the auth token). Fetched once per cover in the background, then pushed again.
    fn media_cover(&mut self, art: String, cx: &mut Context<Self>) -> Option<String> {
        if let Some((id, url)) = &self.media_art
            && *id == art
        {
            return url.clone();
        }
        // already on disk: no round trip (and no logo flash before it)
        if let Some(url) = crate::notify::cached_cover(&art).and_then(|p| crate::media::file_url(&p)) {
            self.media_art = Some((art, Some(url.clone())));
            return Some(url);
        }
        self.media_art = Some((art.clone(), None));
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let a = art.clone();
            let url = cx
                .background_executor()
                .spawn(async move { crate::notify::cover_file(&a, client.as_deref()).and_then(|p| crate::media::file_url(&p)) })
                .await;
            let _ = this.update(cx, |p, cx| {
                // still the same cover (the song may have changed meanwhile)
                if p.media_art.as_ref().is_some_and(|(id, _)| *id == art) && url.is_some() {
                    p.media_art = Some((art, url));
                    p.push_media(cx);
                }
            });
        })
        .detach();
        None
    }

    // ---- persistence -------------------------------------------------------

    fn mark_dirty(&mut self) {
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    fn save_if_dirty(&mut self) {
        // positions drift while playing; save those every few seconds too
        let dirty = self.dirty_since.take().is_some();
        if !dirty && !self.playing {
            return;
        }
        let Some(client) = &self.client else { return };
        // and on the server (so another device can resume), at most every 20 s
        if self.settings.sync_queue && !self.queue.is_empty() && self.last_sync.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
            self.last_sync = Some(Instant::now());
            let c = client.clone();
            let ids: Vec<String> = self.queue.iter().take(500).map(|s| s.id.clone()).collect();
            let current = self.current().map(|s| s.id.clone());
            let pos = self.live_position();
            std::thread::spawn(move || {
                if let Err(e) = c.save_play_queue(&ids, current.as_deref(), pos) {
                    eprintln!("[resonance] couldn't sync the queue: {e}");
                }
            });
        }
        config::save(
            "queue.json",
            &SavedQueue {
                server: client.server.id.clone(),
                songs: self.queue.clone(),
                index: self.index.unwrap_or(0),
                position: self.live_position(),
            },
        );
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(client) = &self.client else { return };
        let saved: SavedQueue = config::load("queue.json");
        if saved.server != client.server.id || saved.songs.is_empty() {
            self.queue.clear();
            self.index = None;
            // nothing here: pick up where another device left off
            if self.settings.sync_queue {
                let c = client.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx.background_executor().spawn(async move { c.play_queue() }).await;
                    let Ok((songs, current, pos)) = res else { return };
                    let _ = this.update(cx, |p, cx| {
                        if !p.queue.is_empty() || songs.is_empty() {
                            return;
                        }
                        p.index = Some(current.and_then(|id| songs.iter().position(|s| s.id == id)).unwrap_or(0));
                        p.queue = songs;
                        p.position = pos;
                        p.duration = p.current().map(|s| s.dur()).unwrap_or(0.0);
                        cx.emit(PlayerEvent::Track);
                        cx.notify();
                    });
                })
                .detach();
            }
        } else {
            self.index = Some(saved.index.min(saved.songs.len() - 1));
            self.queue = saved.songs;
            self.position = saved.position;
            self.duration = self.current().map(|s| s.dur()).unwrap_or(0.0);
        }
        cx.emit(PlayerEvent::Track);
        cx.notify();
    }
}
