//! The playback engine: one thread that opens tracks, decodes them with
//! symphonia, resamples with rubato (sample-rate conversion *and* speed, with
//! pitch following speed like a turntable) and feeds the output ring buffer.
//!
//! Position is tracked with "marks": each chunk written to the output records
//! which source time it ends at. Comparing those with the number of frames the
//! device has actually played gives a sample-accurate position, a gapless
//! track-change notification, and the end-of-queue signal.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ringbuf::traits::{Observer, Producer};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Indexing, Resampler, SincInterpolationParameters, SincInterpolationType, WindowFunction};
use serde::Serialize;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

use super::output::{self, Output, Shared};
use super::source::{HttpSource, Progress};

const CHUNK: usize = 1024;
const TICK: Duration = Duration::from_millis(100);

/// What the server actually delivered (not what was requested).
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StreamFormat {
    pub codec: String,
    pub mime: Option<String>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub channels: Option<usize>,
    /// Average bitrate in kbps.
    pub bitrate: Option<f64>,
    /// false while based on Content-Length (an estimate when transcoding),
    /// true once measured from the completed download.
    pub exact: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AudioEvent {
    Loaded { id: String, dur: f64, format: StreamFormat },
    Format { id: String, format: StreamFormat },
    Time { id: String, pos: f64, dur: f64 },
    State { playing: bool },
    Track { id: String, dur: f64, format: StreamFormat },
    Ended { id: String },
    Error { id: String, message: String, unsupported: bool },
}

/// Where the engine sends its events (the Tauri app, or a test).
pub type EventSink = Box<dyn Fn(AudioEvent) + Send>;

pub enum Cmd {
    Load {
        id: String,
        url: String,
        ext: Option<String>,
        start: f64,
        autoplay: bool,
    },
    /// `fade`: this song may crossfade in (false between consecutive album tracks).
    Preload {
        id: String,
        url: String,
        ext: Option<String>,
        fade: bool,
    },
    /// Crossfade length in seconds; 0 = off.
    Crossfade(f64),
    ClearPreload,
    Play,
    Pause,
    Seek(f64),
    Speed(f64),
    Volume(f32),
    Stop,
    SetDevice(Option<String>),
    Opened {
        token: u64,
        preload: bool,
        start: f64,
        autoplay: bool,
        result: Result<Opened, OpenErr>,
    },
}

pub struct Opened {
    id: String,
    format_info: StreamFormat,
    progress: Progress,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    params: AudioCodecParameters,
    track_id: u32,
    rate: u32,
    tb: Option<TimeBase>,
    dur: f64,
}

pub struct OpenErr {
    id: String,
    message: String,
    unsupported: bool,
}

/// Symphonia's built-in codecs plus the pure-Rust Opus decoder. Registered at
/// fallback tier so a future first-party Opus decoder would take precedence.
fn codecs() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut r = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut r);
        r.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        r
    })
}

fn decoder_opts() -> AudioDecoderOptions {
    let mut o = AudioDecoderOptions::default();
    o.gapless = true; // trim encoder delay/padding so albums play without gaps
    o
}

fn open_track(id: String, url: &str, ext: Option<String>) -> Result<Opened, OpenErr> {
    let fail = |message: String, unsupported: bool| OpenErr { id: id.clone(), message, unsupported };
    let (src, ctype, progress) = HttpSource::open(url).map_err(|m| fail(m, false))?;
    super::source::remember(&id, &progress);
    let byte_len = src.len();
    let mss = MediaSourceStream::new(Box::new(src), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = &ext {
        hint.with_extension(e);
    }
    if let Some(ct) = &ctype {
        hint.mime_type(ct);
    }
    let format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| fail(format!("can't read this file: {e}"), matches!(e, SymError::Unsupported(_))))?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| fail("no audio track".into(), true))?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).cloned().ok_or_else(|| fail("not an audio track".into(), true))?;
    let decoder = codecs().make_audio_decoder(&params, &decoder_opts()).map_err(|e| fail(format!("unsupported codec: {e}"), true))?;
    let rate = params.sample_rate.unwrap_or(44_100);
    let tb = track.time_base;
    let dur = match (track.num_frames, tb) {
        (Some(n), Some(tb)) => tb.calc_time(Timestamp::new(n as i64)).map(|t| t.as_secs_f64()).unwrap_or(0.0),
        (Some(n), None) => n as f64 / rate as f64,
        _ => 0.0,
    };
    let track_id = track.id;
    let codec = codecs()
        .get_audio_decoder(params.codec)
        .map(|d| d.codec.info.short_name.to_string())
        .unwrap_or_else(|| ext.clone().unwrap_or_else(|| "unknown".into()));
    let format_info = StreamFormat {
        codec,
        mime: ctype,
        sample_rate: params.sample_rate,
        bit_depth: params.bits_per_sample,
        channels: params.channels.as_ref().map(|c| c.count()),
        bitrate: match (byte_len, dur > 0.0) {
            (Some(n), true) => Some(n as f64 * 8.0 / dur / 1000.0),
            _ => None,
        },
        exact: false,
    };
    Ok(Opened { id, format_info, progress, format, decoder, params, track_id, rate, tb, dur })
}

/// Decodes a whole file in memory to mid ((L+R)/2) and side ((L-R)/2)
/// channels, for analysis (the lyrics word timing). Mono files have a silent
/// side. Returns (sample rate, mid, side).
pub fn decode_mid_side(bytes: Vec<u8>) -> Option<(u32, Vec<f32>, Vec<f32>)> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe().probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default()).ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).cloned()?;
    let track_id = track.id;
    let rate = params.sample_rate?;
    let mut decoder = codecs().make_audio_decoder(&params, &decoder_opts()).ok()?;
    let (mut mid, mut side, mut scratch) = (Vec::new(), Vec::new(), Vec::new());
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) | Err(SymError::IoError(_)) => break,
            Err(SymError::ResetRequired) => {
                decoder = codecs().make_audio_decoder(&params, &decoder_opts()).ok()?;
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        let Ok(buf) = decoder.decode(&packet) else { continue };
        let ch = buf.spec().channels().count().max(1);
        scratch.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut scratch[..]);
        for f in scratch.chunks_exact(ch) {
            let (l, r) = if ch == 1 { (f[0], f[0]) } else { (f[0], f[1]) };
            mid.push((l + r) * 0.5);
            side.push((l - r) * 0.5);
        }
    }
    (!mid.is_empty()).then_some((rate, mid, side))
}

fn make_resampler(in_rate: u32, out_rate: u32, speed: f64) -> Async<f32> {
    // Cubic sinc interpolation: same quality as an offline FFT resampler. The
    // anti-alias cutoff is fixed at construction, so a new resampler is built
    // for every speed (speeding up is effectively downsampling).
    let params = SincInterpolationParameters {
        sinc_len: 192,
        f_cutoff: None,
        oversampling_factor: 128,
        interpolation: SincInterpolationType::Cubic,
        window: WindowFunction::BlackmanHarris2,
    };
    let ratio = out_rate as f64 / (in_rate as f64 * speed);
    Async::<f32>::new_sinc(ratio, 1.0, &params, CHUNK, 2, FixedAsync::Input).expect("resampler")
}

struct Track {
    o: Opened,
    generation: u64,
    rs: Async<f32>,
    ratio: f64,
    /// Output frames still to drop (resampler start-up delay).
    rs_skip: usize,
    /// Input frames given to / output frames taken from the current resampler.
    rs_in: u64,
    rs_out: u64,
    outbuf: Vec<f32>,
    /// Decoded, not yet resampled audio (interleaved stereo).
    inbuf: Vec<f32>,
    /// Source frame index of `inbuf[0]`.
    inbuf_start: u64,
    /// Source frame index of the next decoded frame.
    next_frame: u64,
    /// After an accurate seek, decoded frames before this index are dropped.
    skip_until: u64,
    scratch: Vec<f32>,
    eof: bool,
    finished: bool,
}

impl Track {
    fn new(o: Opened, generation: u64, out_rate: u32, speed: f64) -> Self {
        let rs = make_resampler(o.rate, out_rate, speed);
        let rs_skip = rs.output_delay();
        let outbuf = vec![0.0; rs.output_frames_max() * 2];
        Track {
            ratio: out_rate as f64 / (o.rate as f64 * speed),
            o,
            generation,
            rs,
            rs_skip,
            rs_in: 0,
            rs_out: 0,
            outbuf,
            inbuf: Vec::with_capacity(CHUNK * 8),
            inbuf_start: 0,
            next_frame: 0,
            skip_until: 0,
            scratch: Vec::new(),
            eof: false,
            finished: false,
        }
    }

    fn rebuild_resampler(&mut self, out_rate: u32, speed: f64) {
        self.rs = make_resampler(self.o.rate, out_rate, speed);
        self.ratio = out_rate as f64 / (self.o.rate as f64 * speed);
        self.rs_skip = self.rs.output_delay();
        self.rs_in = 0;
        self.rs_out = 0;
        self.outbuf.resize(self.rs.output_frames_max() * 2, 0.0);
    }

    fn ts_to_frame(&self, ts: Timestamp) -> u64 {
        match self.o.tb {
            Some(tb) => tb.calc_time(ts).map(|t| (t.as_secs_f64() * self.o.rate as f64).round().max(0.0) as u64).unwrap_or(0),
            None => ts.get().max(0) as u64,
        }
    }

    fn seek(&mut self, pos: f64, out_rate: u32, speed: f64) -> Result<f64, String> {
        let time = Time::try_from_secs_f64(pos.max(0.0)).unwrap_or_default();
        let seeked = self.o.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.o.track_id) }).map_err(|e| e.to_string())?;
        let required = self.ts_to_frame(seeked.required_ts);
        let actual = self.ts_to_frame(seeked.actual_ts);
        self.o.decoder.reset();
        self.next_frame = actual;
        self.skip_until = required;
        self.inbuf.clear();
        self.inbuf_start = required.max(actual);
        self.eof = false;
        self.finished = false;
        self.rebuild_resampler(out_rate, speed);
        Ok(self.inbuf_start as f64 / self.o.rate as f64)
    }

    /// Decodes one packet into `inbuf`. Returns false at end of stream.
    fn decode_packet(&mut self) -> bool {
        loop {
            let packet = match self.o.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return false,
                Err(SymError::IoError(_)) => return false,
                Err(SymError::ResetRequired) => {
                    if let Ok(d) = codecs().make_audio_decoder(&self.o.params, &decoder_opts()) {
                        self.o.decoder = d;
                    }
                    continue;
                }
                Err(e) => {
                    eprintln!("[resonance] demux error: {e}");
                    return false;
                }
            };
            if packet.track_id != self.o.track_id {
                continue;
            }
            let buf = match self.o.decoder.decode(&packet) {
                Ok(b) => b,
                Err(SymError::DecodeError(e)) => {
                    eprintln!("[resonance] decode error (skipping packet): {e}");
                    continue;
                }
                Err(SymError::IoError(_)) => return false,
                Err(e) => {
                    eprintln!("[resonance] decoder failed: {e}");
                    return false;
                }
            };
            let ch = buf.spec().channels().count().max(1);
            let frames = buf.frames();
            self.scratch.resize(buf.samples_interleaved(), 0.0);
            buf.copy_to_slice_interleaved(&mut self.scratch[..]);
            let first = self.next_frame;
            self.next_frame += frames as u64;
            let drop = self.skip_until.saturating_sub(first).min(frames as u64) as usize;
            for f in drop..frames {
                let (l, r) = if ch == 1 {
                    let s = self.scratch[f];
                    (s, s)
                } else {
                    (self.scratch[f * ch], self.scratch[f * ch + 1])
                };
                self.inbuf.push(l);
                self.inbuf.push(r);
            }
            return true;
        }
    }
}

#[derive(Clone, Copy)]
struct Mark {
    frame: u64, // output frame index (cumulative) where this chunk ends
    src: f64,   // source position (s) at that point
    generation: u64,
}

/// Audio produced but not yet in the device ring, plus position marks.
struct Sink {
    pending: Vec<f32>,
    pending_pos: usize,
    appended: u64,
    marks: VecDeque<Mark>,
}

impl Sink {
    fn append(&mut self, samples: &[f32], src_end: f64, generation: u64) {
        if samples.is_empty() {
            return;
        }
        self.pending.extend_from_slice(samples);
        self.appended += (samples.len() / 2) as u64;
        self.marks.push_back(Mark { frame: self.appended, src: src_end, generation });
    }
    fn mark_start(&mut self, src: f64, generation: u64) {
        self.marks.push_back(Mark { frame: self.appended, src, generation });
    }
    fn clear(&mut self, base: u64) {
        self.pending.clear();
        self.pending_pos = 0;
        self.marks.clear();
        self.appended = base;
    }
}

/// Runs the resampler over whatever is in `t.inbuf`, appending to the sink.
fn resample(t: &mut Track, sink: &mut Sink, flush: bool) {
    let need = t.rs.input_frames_next();
    let have = t.inbuf.len() / 2;
    if have < need && !flush {
        return;
    }
    let frames_in = have.min(need);
    let out_max = t.rs.output_frames_max();
    let (used, written) = {
        let input = InterleavedSlice::new(&t.inbuf[..frames_in * 2], 2, frames_in).expect("input");
        let mut output = InterleavedSlice::new_mut(&mut t.outbuf[..out_max * 2], 2, out_max).expect("output");
        let indexing = if frames_in < need { Some(Indexing::new().partial_len(frames_in)) } else { None };
        match t.rs.process_into_buffer(&input, &mut output, indexing.as_ref()) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[resonance] resampler error: {e}");
                t.inbuf.clear();
                return;
            }
        }
    };
    let real_in = used.min(frames_in);
    t.inbuf.drain(..real_in * 2);
    t.inbuf_start += real_in as u64;
    t.rs_in += real_in as u64;

    let skip = t.rs_skip.min(written);
    t.rs_skip -= skip;
    let mut take = written - skip;
    if flush {
        // never emit more than the input actually warrants (trims the silent tail)
        let target = (t.rs_in as f64 * t.ratio).round() as u64;
        take = take.min(target.saturating_sub(t.rs_out) as usize);
    }
    t.rs_out += take as u64;
    let delay_s = t.rs.output_delay() as f64 / t.ratio / t.o.rate as f64;
    let src_end = (t.inbuf_start as f64 / t.o.rate as f64 - delay_s).max(0.0);
    sink.append(&t.outbuf[skip * 2..(skip + take) * 2], src_end, t.generation);
}

/// Emits the remaining resampler tail once the decoder is exhausted.
fn flush_track(t: &mut Track, sink: &mut Sink) {
    let target = (t.rs_in as f64 * t.ratio).round() as u64 + (t.inbuf.len() / 2) as u64;
    let mut guard = 0;
    while (!t.inbuf.is_empty() || t.rs_out < (t.rs_in as f64 * t.ratio).round() as u64) && guard < 64 {
        resample(t, sink, true);
        guard += 1;
        if t.inbuf.is_empty() && t.rs_out >= target {
            break;
        }
    }
    t.finished = true;
}

/// Advances a track by one step (decode a packet, resample, or flush the tail
/// at the end). Returns false once it has nothing more to give.
fn step(t: &mut Track, sink: &mut Sink) -> bool {
    if t.finished {
        return false;
    }
    let need = t.rs.input_frames_next();
    if t.inbuf.len() / 2 < need && !t.eof {
        if !t.decode_packet() {
            t.eof = true;
        }
    } else if t.inbuf.len() / 2 >= need {
        resample(t, sink, false);
    } else {
        flush_track(t, sink);
    }
    true
}

/// A crossfade in progress: the outgoing track (`Engine::cur`) and the
/// incoming one are produced side by side into their own buffers and mixed
/// with an equal-power curve. Position marks already belong to the incoming
/// track, so the UI switches to it as the fade begins.
struct Fade {
    b: Track,
    a_sink: Sink,
    b_sink: Sink,
    /// output frames mixed so far / in the whole fade
    done: u64,
    total: u64,
}

fn scratch_sink() -> Sink {
    Sink { pending: Vec::new(), pending_pos: 0, appended: 0, marks: VecDeque::new() }
}

struct Reported {
    generation: u64,
    id: String,
    dur: f64,
    playing: bool,
    last_tick: Instant,
}

pub struct Engine {
    sink_events: EventSink,
    rx: Receiver<Cmd>,
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
    out: Option<Output>,
    device: Option<String>,
    cur: Option<Track>,
    next: Option<Opened>,
    /// whether `next` may crossfade in
    next_fade: bool,
    crossfade: f64,
    xf: Option<Fade>,
    sink: Sink,
    speed: f64,
    generation: u64,
    gens: VecDeque<(u64, String, f64, StreamFormat, Progress)>,
    /// Download of the reported track, until its exact bitrate has been sent.
    measuring: Option<(String, f64, StreamFormat, Progress)>,
    load_token: u64,
    preload_token: u64,
    eof_at: Option<(u64, String)>,
    rep: Reported,
    /// Output stream frozen in the sound server while paused.
    corked: bool,
    /// When to cork after a pause (once the fade-out has finished).
    cork_at: Option<Instant>,
}

impl Engine {
    pub fn spawn(sink_events: EventSink, tx: Sender<Cmd>, rx: Receiver<Cmd>, shared: Arc<Shared>) {
        std::thread::Builder::new().name("audio-engine".into()).spawn(move || Engine::new(sink_events, tx, rx, shared).run()).expect("audio thread");
    }

    fn new(sink_events: EventSink, tx: Sender<Cmd>, rx: Receiver<Cmd>, shared: Arc<Shared>) -> Self {
        Engine {
            sink_events,
            rx,
            tx,
            shared,
            out: None,
            device: None,
            cur: None,
            next: None,
            next_fade: false,
            crossfade: 0.0,
            xf: None,
            sink: Sink { pending: Vec::new(), pending_pos: 0, appended: 0, marks: VecDeque::new() },
            speed: 1.0,
            generation: 0,
            gens: VecDeque::new(),
            measuring: None,
            load_token: 0,
            preload_token: 0,
            eof_at: None,
            corked: false,
            cork_at: None,
            rep: Reported { generation: 0, id: String::new(), dur: 0.0, playing: false, last_tick: Instant::now() },
        }
    }

    fn emit(&self, ev: AudioEvent) {
        (self.sink_events)(ev);
    }

    fn out_rate(&self) -> u32 {
        self.out.as_ref().map(|o| o.rate).unwrap_or(48_000)
    }

    fn ensure_output(&mut self) -> bool {
        if self.out.is_some() && !self.shared.stream_error.load(Ordering::Relaxed) {
            return true;
        }
        let reopen = self.out.is_some();
        let pos = self.position().map(|(_, p)| p);
        self.out = None;
        self.shared.stream_error.store(false, Ordering::Relaxed);
        match output::open(self.device.as_deref(), self.shared.clone()) {
            Ok(o) => {
                self.out = Some(o);
                self.corked = false;
                self.cork_at = None;
                if reopen {
                    self.reposition(pos.unwrap_or(0.0));
                }
                true
            }
            Err(e) => {
                eprintln!("[resonance] can't open audio output: {e}");
                false
            }
        }
    }

    fn run(&mut self) {
        loop {
            let busy = self.wants_to_produce();
            let wait = if busy { Duration::ZERO } else { Duration::from_millis(10) };
            match self.rx.recv_timeout(wait) {
                Ok(cmd) => {
                    self.handle(cmd);
                    while let Ok(cmd) = self.rx.try_recv() {
                        self.handle(cmd);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.shared.stream_error.load(Ordering::Relaxed) {
                self.ensure_output();
            }
            if let Some(at) = self.cork_at {
                if Instant::now() >= at {
                    self.cork_at = None;
                    if self.shared.paused.load(Ordering::Relaxed) {
                        self.corked = self.out.as_ref().map(|o| o.cork()).unwrap_or(false);
                    }
                }
            }
            self.pump();
            if self.rep.last_tick.elapsed() >= TICK {
                self.tick();
            }
        }
    }

    fn wants_to_produce(&self) -> bool {
        let Some(out) = &self.out else { return false };
        let has_pending = self.sink.pending_pos < self.sink.pending.len();
        let can_make = self.xf.is_some() || self.cur.as_ref().map(|t| !t.finished).unwrap_or(false);
        (has_pending || can_make) && out.prod.vacant_len() >= CHUNK * 4
    }

    /// Moves pending audio into the ring and produces more while there's room.
    fn pump(&mut self) {
        for _ in 0..16 {
            let Some(out) = self.out.as_mut() else { return };
            if self.sink.pending_pos < self.sink.pending.len() {
                let vacant = out.prod.vacant_len() / 2 * 2;
                let end = (self.sink.pending_pos + vacant).min(self.sink.pending.len());
                let n = out.prod.push_slice(&self.sink.pending[self.sink.pending_pos..end]);
                self.sink.pending_pos += n;
                if self.sink.pending_pos < self.sink.pending.len() {
                    return; // ring full
                }
                self.sink.pending.clear();
                self.sink.pending_pos = 0;
            }
            if out.prod.vacant_len() < CHUNK * 4 || !self.produce() {
                return;
            }
        }
    }

    /// Decodes/resamples a little more audio. Returns false if nothing to do.
    fn produce(&mut self) -> bool {
        if self.xf.is_some() {
            return self.produce_fade();
        }
        match &self.cur {
            Some(t) if !t.finished => {}
            _ => return false,
        }
        if self.fade_due() {
            self.start_fade();
            return true;
        }
        let Some(t) = self.cur.as_mut() else { return false };
        step(t, &mut self.sink);
        if t.finished {
            // end of this track
            let id = t.o.id.clone();
            if let Some(next) = self.next.take() {
                self.begin_track(next, 0.0, true); // gapless: keep appending
            } else {
                self.eof_at = Some((self.sink.appended, id));
            }
        }
        true
    }

    /// Time to start crossfading into the preloaded song?
    fn fade_due(&self) -> bool {
        if self.crossfade < 0.5 || !self.next_fade || self.next.is_none() {
            return false;
        }
        let Some(t) = &self.cur else { return false };
        let dur = t.o.dur;
        if dur <= self.crossfade * 2.5 {
            return false; // short tracks just play through
        }
        t.inbuf_start as f64 / t.o.rate as f64 >= dur - self.crossfade
    }

    fn start_fade(&mut self) {
        let (Some(o), Some(a)) = (self.next.take(), self.cur.as_ref()) else { return };
        self.next_fade = false;
        let left = (a.o.dur - a.inbuf_start as f64 / a.o.rate as f64).clamp(0.5, self.crossfade);
        self.generation += 1;
        let generation = self.generation;
        self.gens.push_back((generation, o.id.clone(), o.dur, o.format_info.clone(), o.progress.clone()));
        while self.gens.len() > 4 {
            self.gens.pop_front();
        }
        let (rate, speed) = (self.out_rate(), self.speed);
        let b = Track::new(o, generation, rate, speed);
        self.sink.mark_start(0.0, generation);
        let total = (left * rate as f64 / speed).max(1.0) as u64;
        self.xf = Some(Fade { b, a_sink: scratch_sink(), b_sink: scratch_sink(), done: 0, total });
    }

    fn produce_fade(&mut self) -> bool {
        let (rate, speed) = (self.out_rate() as f64, self.speed);
        let Some(f) = self.xf.as_mut() else { return false };
        let a_live = self.cur.as_ref().is_some_and(|t| !t.finished);
        // keep about a chunk of each side ready
        if f.a_sink.pending.len() / 2 < CHUNK && a_live {
            if let Some(a) = self.cur.as_mut() {
                step(a, &mut f.a_sink);
            }
            f.a_sink.marks.clear();
            return true;
        }
        if f.b_sink.pending.len() / 2 < CHUNK && !f.b.finished {
            step(&mut f.b, &mut f.b_sink);
            f.b_sink.marks.clear();
            return true;
        }
        let (na, nb) = (f.a_sink.pending.len() / 2, f.b_sink.pending.len() / 2);
        let (a_done, b_done) = (!a_live, f.b.finished);
        let n = match (a_done, b_done) {
            (true, true) => na.max(nb),
            (true, false) => nb,
            (false, true) => na,
            (false, false) => na.min(nb),
        };
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            let p = ((f.done + i as u64) as f64 / f.total as f64).min(1.0) as f32 * std::f32::consts::FRAC_PI_2;
            let (ga, gb) = (p.cos(), p.sin());
            for ch in 0..2 {
                let av = f.a_sink.pending.get(i * 2 + ch).copied().unwrap_or(0.0);
                let bv = f.b_sink.pending.get(i * 2 + ch).copied().unwrap_or(0.0);
                out.push(av * ga + bv * gb);
            }
        }
        f.a_sink.pending.drain(..(n * 2).min(f.a_sink.pending.len()));
        f.b_sink.pending.drain(..(n * 2).min(f.b_sink.pending.len()));
        f.done += n as u64;
        let generation = f.b.generation;
        let src = f.done as f64 / rate * speed;
        self.sink.append(&out, src, generation);
        let finished = f.done >= f.total || (a_done && f.a_sink.pending.is_empty()) || (a_done && b_done && n == 0);
        if finished {
            // the outgoing track is silent now: carry on with the new one alone
            if let Some(f) = self.xf.take() {
                let rest = f.b_sink.pending.len() / 2;
                let src = (f.done + rest as u64) as f64 / rate * speed;
                self.sink.append(&f.b_sink.pending, src, generation);
                self.cur = Some(f.b);
            }
        }
        true
    }

    /// Ends a crossfade at once, keeping the incoming track (seek, device change).
    fn collapse_fade(&mut self) {
        if let Some(f) = self.xf.take() {
            self.cur = Some(f.b);
        }
    }

    fn flush_output(&mut self) {
        // While corked the callback isn't running; it clears stale audio first
        // thing when it resumes, so there's nothing to wait for.
        let base = if self.out.is_some() && !self.corked {
            let g = self.shared.flush_gen.fetch_add(1, Ordering::AcqRel) + 1;
            let t0 = Instant::now();
            while self.shared.flush_ack.load(Ordering::Acquire) < g && t0.elapsed() < Duration::from_millis(200) {
                std::thread::sleep(Duration::from_millis(1));
            }
            self.shared.consumed.load(Ordering::Acquire)
        } else {
            self.shared.consumed.load(Ordering::Acquire)
        };
        self.sink.clear(base);
        self.eof_at = None;
    }

    fn begin_track(&mut self, o: Opened, start: f64, gapless: bool) {
        self.generation += 1;
        let generation = self.generation;
        let (id, dur, fmt, progress) = (o.id.clone(), o.dur, o.format_info.clone(), o.progress.clone());
        self.gens.push_back((generation, id.clone(), dur, fmt.clone(), progress.clone()));
        while self.gens.len() > 4 {
            self.gens.pop_front();
        }
        let mut t = Track::new(o, generation, self.out_rate(), self.speed);
        let mut at = 0.0;
        if start > 0.5 {
            match t.seek(start, self.out_rate(), self.speed) {
                Ok(p) => at = p,
                Err(e) => eprintln!("[resonance] initial seek failed: {e}"),
            }
        }
        if !gapless {
            self.flush_output();
            self.rep.generation = generation;
            self.rep.id = id.clone();
            self.rep.dur = dur;
            self.measuring = Some((id.clone(), dur, fmt.clone(), progress));
            self.emit(AudioEvent::Loaded { id, dur, format: fmt });
        }
        self.sink.mark_start(at, generation);
        self.cur = Some(t);
    }

    fn reposition(&mut self, pos: f64) {
        self.collapse_fade();
        let (rate, speed) = (self.out_rate(), self.speed);
        if let Some(t) = self.cur.as_mut() {
            match t.seek(pos, rate, speed) {
                Ok(at) => {
                    let generation = t.generation;
                    self.flush_output();
                    self.sink.mark_start(at, generation);
                }
                Err(e) => eprintln!("[resonance] seek failed: {e}"),
            }
        }
    }

    fn set_playing(&mut self, playing: bool) {
        if playing {
            // resume straight away: uncork first, then let the callback fade in
            self.cork_at = None;
            if self.corked {
                if let Some(o) = &self.out {
                    o.uncork();
                }
                self.corked = false;
            }
        } else if !self.corked {
            // let the ~10 ms fade-out finish, then freeze the stream so audio
            // already buffered in the sound server doesn't keep playing
            self.cork_at = Some(Instant::now() + Duration::from_millis(40));
        }
        self.shared.paused.store(!playing, Ordering::Relaxed);
        if self.rep.playing != playing {
            self.rep.playing = playing;
            self.emit(AudioEvent::State { playing });
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load { id, url, ext, start, autoplay } => {
                self.load_token += 1;
                let token = self.load_token;
                // already opened ahead of time for gapless playback?
                if self.next.as_ref().map(|n| n.id == id).unwrap_or(false) {
                    let o = self.next.take().unwrap();
                    self.xf = None;
                    if self.ensure_output() {
                        self.begin_track(o, start, false);
                        self.set_playing(autoplay);
                    }
                    return;
                }
                // a different song was picked: anything opened ahead of time (or still
                // opening) was for the old position in the queue and must not play
                self.next = None;
                self.preload_token += 1;
                // stop the current track right away; the new one opens in the background
                self.cur = None;
                self.xf = None;
                self.flush_output();
                if !autoplay {
                    self.set_playing(false);
                }
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let result = open_track(id, &url, ext);
                    let _ = tx.send(Cmd::Opened { token, preload: false, start, autoplay, result });
                });
            }
            Cmd::Preload { id, url, ext, fade } => {
                self.next_fade = fade;
                if self.next.as_ref().map(|n| n.id == id).unwrap_or(false) {
                    return;
                }
                self.next = None;
                self.preload_token += 1;
                let token = self.preload_token;
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let result = open_track(id, &url, ext);
                    let _ = tx.send(Cmd::Opened { token, preload: true, start: 0.0, autoplay: false, result });
                });
            }
            Cmd::ClearPreload => {
                self.preload_token += 1;
                self.next = None;
                self.next_fade = false;
            }
            Cmd::Crossfade(secs) => self.crossfade = secs.clamp(0.0, 12.0),
            Cmd::Opened { token, preload, start, autoplay, result } => {
                if preload {
                    if token == self.preload_token {
                        if let Ok(o) = result {
                            self.next = Some(o);
                        }
                    }
                    return;
                }
                if token != self.load_token {
                    return; // superseded by a newer load
                }
                match result {
                    Ok(o) => {
                        if !self.ensure_output() {
                            self.emit(AudioEvent::Error { id: o.id, message: "no audio output device".into(), unsupported: false });
                            return;
                        }
                        self.begin_track(o, start, false);
                        self.set_playing(autoplay);
                    }
                    Err(e) => self.emit(AudioEvent::Error { id: e.id, message: e.message, unsupported: e.unsupported }),
                }
            }
            Cmd::Play => {
                if self.cur.is_some() {
                    self.set_playing(true);
                }
            }
            Cmd::Pause => self.set_playing(false),
            Cmd::Seek(pos) => self.reposition(pos),
            Cmd::Speed(s) => {
                let s = s.clamp(0.25, 4.0);
                if (s - self.speed).abs() < 1e-6 {
                    return;
                }
                self.speed = s;
                let rate = self.out_rate();
                if let Some(t) = self.cur.as_mut() {
                    t.rebuild_resampler(rate, s);
                }
                if let Some(f) = self.xf.as_mut() {
                    f.b.rebuild_resampler(rate, s);
                }
            }
            Cmd::Volume(v) => self.shared.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed),
            Cmd::Stop => {
                self.load_token += 1;
                self.cur = None;
                self.xf = None;
                self.next = None;
                self.flush_output();
                self.set_playing(false);
            }
            Cmd::SetDevice(dev) => {
                if dev == self.device {
                    return;
                }
                self.device = dev;
                self.collapse_fade();
                let pos = self.position().map(|(_, p)| p);
                self.out = None;
                if self.ensure_output() {
                    let (rate, speed) = (self.out_rate(), self.speed);
                    if let Some(t) = self.cur.as_mut() {
                        t.rebuild_resampler(rate, speed);
                    }
                    if let Some(p) = pos {
                        self.reposition(p);
                    }
                }
            }
        }
    }

    /// (generation, position in seconds) of what the device is playing now.
    /// Output frames that have actually been heard (handed over minus still buffered).
    fn audible(&self) -> u64 {
        self.shared.heard()
    }

    fn position(&mut self) -> Option<(u64, f64)> {
        let consumed = self.audible();
        let marks = &mut self.sink.marks;
        while marks.len() >= 2 && marks[1].frame <= consumed {
            marks.pop_front();
        }
        let a = *marks.front()?;
        let speed = self.speed;
        let rate = self.out.as_ref().map(|o| o.rate).unwrap_or(48_000) as f64;
        if consumed < a.frame {
            return Some((a.generation, a.src));
        }
        let pos = match marks.get(1) {
            Some(b) if b.generation == a.generation && b.frame > a.frame => {
                let f = (consumed - a.frame) as f64 / (b.frame - a.frame) as f64;
                a.src + (b.src - a.src) * f
            }
            _ => a.src + (consumed - a.frame) as f64 / rate * speed,
        };
        Some((a.generation, pos))
    }

    fn tick(&mut self) {
        self.rep.last_tick = Instant::now();
        let consumed = self.audible();

        if let Some((generation, pos)) = self.position() {
            if generation != self.rep.generation {
                // the device just crossed into a gaplessly-queued track
                if let Some((_, id, dur, fmt, progress)) = self.gens.iter().find(|g| g.0 == generation).cloned() {
                    self.rep.generation = generation;
                    self.rep.id = id.clone();
                    self.rep.dur = dur;
                    self.measuring = Some((id.clone(), dur, fmt.clone(), progress));
                    self.emit(AudioEvent::Track { id, dur, format: fmt });
                }
            }
            if self.rep.playing && !self.rep.id.is_empty() {
                let dur = self.rep.dur;
                self.emit(AudioEvent::Time { id: self.rep.id.clone(), pos: if dur > 0.0 { pos.min(dur) } else { pos }, dur });
            }
        }

        // once the whole file has arrived, report the bitrate actually received
        if let Some((id, dur, fmt, progress)) = &self.measuring {
            if progress.done() && *dur > 0.0 {
                let mut f = fmt.clone();
                f.bitrate = Some(progress.bytes() as f64 * 8.0 / dur / 1000.0);
                f.exact = true;
                let id = id.clone();
                self.measuring = None;
                self.emit(AudioEvent::Format { id, format: f });
            }
        }

        if let Some((frame, id)) = self.eof_at.clone() {
            if consumed >= frame {
                self.eof_at = None;
                self.cur = None;
                self.shared.paused.store(true, Ordering::Relaxed);
                self.rep.playing = false;
                self.emit(AudioEvent::Ended { id });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn make_wav(secs: f64, rate: u32) -> Vec<u8> {
        let frames = (secs * rate as f64) as usize;
        let mut pcm = Vec::with_capacity(frames * 4);
        for i in 0..frames {
            let v = ((i as f64 / rate as f64 * 440.0 * std::f64::consts::TAU).sin() * 12000.0) as i16;
            pcm.extend_from_slice(&v.to_le_bytes());
            pcm.extend_from_slice(&v.to_le_bytes());
        }
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        wav.extend_from_slice(&pcm);
        wav
    }

    /// Serves bytes over HTTP on a random local port.
    fn serve(bytes: Vec<u8>, ctype: &'static str, name: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut req = [0u8; 2048];
                let _ = s.read(&mut req);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&bytes);
            }
        });
        format!("http://127.0.0.1:{port}/{name}")
    }

    fn serve_wav(secs: f64, rate: u32) -> String {
        serve(make_wav(secs, rate), "audio/wav", "t.wav")
    }

    /// Encodes a 440 Hz tone to Ogg Opus with ffmpeg (None if ffmpeg/libopus is missing).
    fn make_opus(secs: f64) -> Option<Vec<u8>> {
        let dir = std::env::temp_dir().join(format!("resonance-opus-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let wav = dir.join("in.wav");
        let opus = dir.join("out.opus");
        std::fs::write(&wav, make_wav(secs, 48_000)).ok()?;
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&wav)
            .args(["-c:a", "libopus", "-b:a", "128k"])
            .arg(&opus)
            .status()
            .ok()?
            .success();
        let bytes = if ok { std::fs::read(&opus).ok() } else { None };
        let _ = std::fs::remove_dir_all(&dir);
        bytes
    }

    fn run_to_end(t: &mut Track, sink: &mut Sink) {
        loop {
            let need = t.rs.input_frames_next();
            if t.inbuf.len() / 2 < need && !t.eof {
                if !t.decode_packet() {
                    t.eof = true;
                }
                continue;
            }
            if t.inbuf.len() / 2 >= need {
                resample(t, sink, false);
                continue;
            }
            flush_track(t, sink);
            break;
        }
    }

    #[test]
    fn length_and_position_are_exact_at_any_speed() {
        let url = serve_wav(3.0, 44_100);
        for speed in [1.0, 0.5, 1.5] {
            let o = open_track("t".into(), &url, Some("wav".into())).unwrap_or_else(|e| panic!("{}", e.message));
            assert!((o.dur - 3.0).abs() < 0.01, "duration {}", o.dur);
            let f = &o.format_info;
            assert!(f.codec.starts_with("pcm"), "codec {}", f.codec);
            assert_eq!((f.sample_rate, f.bit_depth, f.channels), (Some(44_100), Some(16), Some(2)));
            let br = f.bitrate.expect("bitrate");
            assert!((br - 1411.2).abs() < 2.0, "wav bitrate {br}");
            let mut t = Track::new(o, 1, 48_000, speed);
            let mut sink = Sink { pending: vec![], pending_pos: 0, appended: 0, marks: VecDeque::new() };
            sink.mark_start(0.0, 1);
            run_to_end(&mut t, &mut sink);
            let expected = 3.0 * 48_000.0 / speed;
            let got = sink.appended as f64;
            assert!((got - expected).abs() <= 2.0, "speed {speed}: {got} frames, expected {expected}");
            let last = sink.marks.back().unwrap();
            assert!((last.src - 3.0).abs() < 0.01, "speed {speed}: last mark at {}s", last.src);
            // marks must be monotonic in both output frames and source time
            let ok = sink.marks.iter().zip(sink.marks.iter().skip(1)).all(|(a, b)| b.frame >= a.frame && b.src >= a.src - 1e-6);
            assert!(ok, "speed {speed}: marks not monotonic");
        }
    }

    #[test]
    fn seek_lands_where_asked() {
        let url = serve_wav(3.0, 44_100);
        let o = open_track("t".into(), &url, Some("wav".into())).unwrap_or_else(|e| panic!("{}", e.message));
        let mut t = Track::new(o, 1, 48_000, 1.0);
        let at = t.seek(1.25, 48_000, 1.0).unwrap();
        assert!((at - 1.25).abs() < 0.005, "seeked to {at}");
        let mut sink = Sink { pending: vec![], pending_pos: 0, appended: 0, marks: VecDeque::new() };
        run_to_end(&mut t, &mut sink);
        let expected = 1.75 * 48_000.0;
        assert!((sink.appended as f64 - expected).abs() <= 2.0, "{} vs {}", sink.appended, expected);
    }

    #[test]
    fn opus_decodes_natively() {
        let Some(bytes) = make_opus(3.0) else {
            eprintln!("skipping: ffmpeg with libopus not available");
            return;
        };
        let url = serve(bytes, "audio/ogg", "t.opus");
        let o = open_track("t".into(), &url, Some("opus".into())).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(o.rate, 48_000);
        assert!((o.dur - 3.0).abs() < 0.03, "opus duration {}", o.dur);
        assert_eq!(o.format_info.codec, "opus");
        assert_eq!(o.format_info.channels, Some(2));
        let br = o.format_info.bitrate.expect("bitrate");
        // 128 kbps target; a 3 s file carries proportionally more header overhead
        assert!(br > 100.0 && br < 175.0, "opus bitrate {br}");
        // the exact figure from the finished download matches the file size
        for _ in 0..50 {
            if o.progress.done() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(o.progress.done(), "download should finish");
        let exact = o.progress.bytes() as f64 * 8.0 / o.dur / 1000.0;
        assert!((exact - br).abs() < 0.5, "measured {exact} vs header {br}");
        let mut t = Track::new(o, 1, 48_000, 1.0);
        let mut sink = Sink { pending: vec![], pending_pos: 0, appended: 0, marks: VecDeque::new() };
        run_to_end(&mut t, &mut sink);
        // pre-skip must be trimmed: length matches the source within a few ms
        let secs = sink.appended as f64 / 48_000.0;
        assert!((secs - 3.0).abs() < 0.03, "opus played for {secs}s");
        // the tone survived the round trip: right level and right frequency
        let left: Vec<f32> = sink.pending.iter().step_by(2).copied().collect();
        let mid = &left[24_000..120_000];
        let rms = (mid.iter().map(|x| x * x).sum::<f32>() / mid.len() as f32).sqrt();
        let expected = 12000.0 / 32768.0 / std::f32::consts::SQRT_2;
        assert!((rms - expected).abs() < 0.05, "rms {rms}, expected ≈{expected}");
        let crossings = mid.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64;
        let freq = crossings / (mid.len() as f64 / 48_000.0);
        assert!((freq - 440.0).abs() < 5.0, "decoded tone at {freq} Hz");
        // and seeking works in Ogg Opus too
        let o = open_track("t".into(), &url, Some("opus".into())).unwrap_or_else(|e| panic!("{}", e.message));
        let mut t = Track::new(o, 1, 48_000, 1.0);
        let at = t.seek(1.5, 48_000, 1.0).unwrap();
        assert!((at - 1.5).abs() < 0.03, "opus seek landed at {at}");
    }

    // ---- end-to-end: the real engine thread on the real (silent) output device ----

    struct Harness {
        tx: Sender<Cmd>,
        events: std::sync::mpsc::Receiver<AudioEvent>,
    }

    impl Harness {
        fn start() -> Self {
            let (tx, rx) = std::sync::mpsc::channel();
            let (etx, erx) = std::sync::mpsc::channel();
            let shared = Arc::new(Shared::new());
            shared.volume.store(0f32.to_bits(), Ordering::Relaxed); // silent
            let sink: EventSink = Box::new(move |ev| {
                let _ = etx.send(ev);
            });
            Engine::spawn(sink, tx.clone(), rx, shared);
            Harness { tx, events: erx }
        }
        fn send(&self, c: Cmd) {
            self.tx.send(c).unwrap();
        }
        /// Waits for the first event matching `f`, returning everything seen on the way.
        fn wait_for(&self, what: &str, secs: f64, f: impl Fn(&AudioEvent) -> bool) -> (AudioEvent, Vec<AudioEvent>) {
            let deadline = Instant::now() + Duration::from_secs_f64(secs);
            let mut seen = vec![];
            while Instant::now() < deadline {
                if let Ok(ev) = self.events.recv_timeout(Duration::from_millis(50)) {
                    if f(&ev) {
                        return (ev, seen);
                    }
                    seen.push(ev);
                }
            }
            let summary: Vec<String> = seen.iter().filter(|e| !matches!(e, AudioEvent::Time { .. })).map(|e| format!("{e:?}")).collect();
            panic!("timed out waiting for {what}; saw: {summary:#?}");
        }
    }

    fn load(h: &Harness, id: &str, url: &str) {
        h.send(Cmd::Load { id: id.into(), url: url.into(), ext: Some("wav".into()), start: 0.0, autoplay: true });
    }

    /// Crossfade without a sound device: drive `produce` directly and check
    /// the songs overlap by the fade length and the position marks hand over
    /// to the incoming song as the fade starts.
    #[test]
    fn crossfade_overlaps_the_songs() {
        let (a, b) = (serve_wav(3.0, 44_100), serve_wav(3.0, 44_100));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut e = Engine::new(Box::new(|_| {}), tx, rx, Arc::new(Shared::new()));
        e.crossfade = 1.0;
        let oa = open_track("A".into(), &a, Some("wav".into())).ok().expect("open A");
        let ob = open_track("B".into(), &b, Some("wav".into())).ok().expect("open B");
        e.begin_track(oa, 0.0, false);
        e.next = Some(ob);
        e.next_fade = true;
        let mut guard = 0;
        let mut b_starts_at = None;
        while e.produce() && guard < 100_000 {
            guard += 1;
            if b_starts_at.is_none() && e.xf.is_some() {
                b_starts_at = Some(e.sink.appended);
            }
        }
        let rate = e.out_rate() as f64;
        let total = e.sink.appended as f64 / rate;
        assert!((total - 5.0).abs() < 0.1, "3 s + 3 s with a 1 s overlap should last ~5 s, got {total:.2}");
        let at = b_starts_at.expect("the fade started") as f64 / rate;
        assert!((at - 2.0).abs() < 0.1, "the fade should start ~1 s before A ends, started at {at:.2}");
        // the last mark belongs to B, ending at its full length
        let last = e.sink.marks.back().copied().expect("marks");
        assert_eq!(last.generation, e.generation);
        assert!((last.src - 3.0).abs() < 0.1, "B ends at {:.2}", last.src);
        assert!(e.xf.is_none(), "the fade handed over to B");
    }

    #[test]
    #[ignore = "uses the audio device; run with --ignored"]
    fn gapless_advance_then_seek_then_end() {
        let (a, b) = (serve_wav(2.0, 44_100), serve_wav(2.0, 44_100));
        let h = Harness::start();
        load(&h, "A", &a);
        h.wait_for("Loaded A", 5.0, |e| matches!(e, AudioEvent::Loaded { id, .. } if id == "A"));
        h.send(Cmd::Preload { id: "B".into(), url: b, ext: Some("wav".into()), fade: false });
        let (_, seen) = h.wait_for("Track B", 6.0, |e| matches!(e, AudioEvent::Track { id, .. } if id == "B"));
        assert!(!seen.iter().any(|e| matches!(e, AudioEvent::Ended { .. })), "A must roll into B, not end");
        // seeking inside the gaplessly-started track must work
        h.send(Cmd::Seek(1.2));
        h.wait_for("B at ≥1.2s after seek", 3.0, |e| matches!(e, AudioEvent::Time { id, pos, .. } if id == "B" && *pos >= 1.15));
        h.wait_for("Ended B", 4.0, |e| matches!(e, AudioEvent::Ended { id } if id == "B"));
    }

    #[test]
    #[ignore = "uses the audio device; run with --ignored"]
    fn jumping_elsewhere_discards_the_preloaded_track() {
        let (a, x, y) = (serve_wav(3.0, 44_100), serve_wav(2.0, 44_100), serve_wav(1.5, 44_100));
        let h = Harness::start();
        load(&h, "A", &a);
        h.wait_for("Loaded A", 5.0, |e| matches!(e, AudioEvent::Loaded { id, .. } if id == "A"));
        h.send(Cmd::Preload { id: "X".into(), url: x, ext: Some("wav".into()), fade: false });
        std::thread::sleep(Duration::from_millis(500)); // let X finish opening
        load(&h, "Y", &y); // the user picks a different song
        h.wait_for("Loaded Y", 5.0, |e| matches!(e, AudioEvent::Loaded { id, .. } if id == "Y"));
        let (_, seen) = h.wait_for("Ended Y", 5.0, |e| matches!(e, AudioEvent::Ended { id } if id == "Y"));
        assert!(!seen.iter().any(|e| matches!(e, AudioEvent::Track { id, .. } if id == "X")), "stale preload X was played after Y");
    }

    #[test]
    #[ignore = "uses the audio device; run with --ignored"]
    fn cleared_preload_is_not_played() {
        let (a, x) = (serve_wav(1.5, 44_100), serve_wav(2.0, 44_100));
        let h = Harness::start();
        load(&h, "A", &a);
        h.wait_for("Loaded A", 5.0, |e| matches!(e, AudioEvent::Loaded { id, .. } if id == "A"));
        h.send(Cmd::Preload { id: "X".into(), url: x, ext: Some("wav".into()), fade: false });
        std::thread::sleep(Duration::from_millis(400));
        h.send(Cmd::ClearPreload); // e.g. the queue changed, X is no longer next
        let (_, seen) = h.wait_for("Ended A", 5.0, |e| matches!(e, AudioEvent::Ended { id } if id == "A"));
        assert!(!seen.iter().any(|e| matches!(e, AudioEvent::Track { .. })), "a cleared preload was played");
    }

    #[test]
    #[ignore = "uses the audio device; run with --ignored"]
    fn pause_is_immediate_and_resume_loses_nothing() {
        let a = serve_wav(4.0, 44_100);
        let h = Harness::start();
        load(&h, "A", &a);
        h.wait_for("Loaded A", 5.0, |e| matches!(e, AudioEvent::Loaded { id, .. } if id == "A"));
        h.wait_for("A playing past 1.2s", 5.0, |e| matches!(e, AudioEvent::Time { pos, .. } if *pos > 1.2));
        h.send(Cmd::Pause);
        let paused_at = Instant::now();
        // position must stop moving almost at once (no buffered audio playing out)
        let mut last = None;
        while paused_at.elapsed() < Duration::from_millis(900) {
            if let Ok(AudioEvent::Time { pos, .. }) = h.events.recv_timeout(Duration::from_millis(30)) {
                last = Some((paused_at.elapsed(), pos));
            }
        }
        if let Some((when, _)) = last {
            assert!(when < Duration::from_millis(150), "position still advancing {when:?} after pause");
        }
        // probe where we stopped, then resume after a second of silence
        std::thread::sleep(Duration::from_millis(1000));
        h.send(Cmd::Play);
        let (ev, _) = h.wait_for("Time after resume", 3.0, |e| matches!(e, AudioEvent::Time { .. }));
        let AudioEvent::Time { pos: resumed, .. } = ev else { unreachable!() };
        let stopped = last.map(|(_, p)| p).unwrap_or(resumed);
        println!("stopped at {stopped:.3}s, resumed reporting {resumed:.3}s");
        assert!(resumed >= stopped - 0.05, "jumped backwards on resume: {stopped} → {resumed}");
        assert!(resumed - stopped < 0.35, "skipped audio on resume: {stopped} → {resumed}");
    }
}
