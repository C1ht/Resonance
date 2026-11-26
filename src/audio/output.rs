//! Audio device output via cpal.
//!
//! The decoder thread writes interleaved stereo f32 into a lock-free ring
//! buffer; the device callback pulls from it, applies volume with a short
//! smoothing ramp (so pause/resume and volume changes never click) and maps
//! stereo onto however many channels the device has.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use ringbuf::traits::{Consumer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use serde::Serialize;

/// Ring buffer length. Short enough that speed changes are heard quickly,
/// long enough to ride out scheduling hiccups.
/// Decoded audio kept ready ahead of the device. Doesn't affect what you hear
/// on play/pause/seek (position counts from the device), but a speed change is
/// heard only after it drains, so keep it short.
const RING_MS: usize = 120;
/// Device/sound-server buffer. PipeWire's usual quantum is ~21 ms; much lower
/// risks crackles when the system is busy.
const DEVICE_BUFFER_MS: u32 = 25;

pub struct Shared {
    pub volume: AtomicU32, // f32 bits
    pub paused: AtomicBool,
    /// Output frames actually played (popped by the device callback).
    pub consumed: AtomicU64,
    pub flush_gen: AtomicU64,
    pub flush_ack: AtomicU64,
    pub stream_error: AtomicBool,
    /// Device clock: every frame written to the device, music or silence.
    pub written: AtomicU64,
    /// Device frame being heard right now (`written` minus the server/device/
    /// Bluetooth buffer reported by the backend).
    pub audible_dev: AtomicU64,
    /// Recent (written, consumed) totals, one entry per callback. Maps the
    /// audible device frame back to how much *music* has actually been heard,
    /// which stays right across pauses (silence queued ahead of new audio) and
    /// at the end of a song (silence after the last note).
    pub hist_w: [AtomicU64; HIST],
    pub hist_c: [AtomicU64; HIST],
    pub hist_n: AtomicU64,
    /// Equalizer: on/off, dB per band (f32 bits), bumped when either changes.
    pub eq_on: AtomicBool,
    pub eq_gains: [AtomicU32; 10],
    pub eq_gen: AtomicU64,
    /// Loudness (RMS of the last callback block, before volume) in four bands:
    /// bass, low mids, high mids, treble. Drives the little playing-bars.
    pub levels: [AtomicU32; 4],
}

pub const HIST: usize = 256;

impl Shared {
    /// Music frames that have actually been heard.
    pub fn heard(&self) -> u64 {
        let n = self.hist_n.load(Ordering::Acquire);
        let consumed = self.consumed.load(Ordering::Acquire);
        if n == 0 {
            return consumed;
        }
        let a = self.audible_dev.load(Ordering::Acquire);
        let mut later: Option<u64> = None; // consumed total at the end of the next newer callback
        for i in 0..(n as usize).min(HIST) {
            let idx = ((n as usize) - 1 - i) % HIST;
            let w = self.hist_w[idx].load(Ordering::Relaxed);
            let c = self.hist_c[idx].load(Ordering::Relaxed);
            if w <= a {
                // the callback after this one wrote its music first, then any silence
                return match later {
                    Some(cn) => c + (a - w).min(cn.saturating_sub(c)),
                    None => c,
                };
            }
            later = Some(c);
        }
        // older than the history window: everything that far back is heard
        later.unwrap_or(consumed)
    }
}

impl Shared {
    pub fn new() -> Self {
        Shared {
            volume: AtomicU32::new(0.64f32.to_bits()),
            paused: AtomicBool::new(true),
            consumed: AtomicU64::new(0),
            flush_gen: AtomicU64::new(0),
            flush_ack: AtomicU64::new(0),
            stream_error: AtomicBool::new(false),
            written: AtomicU64::new(0),
            audible_dev: AtomicU64::new(0),
            hist_w: std::array::from_fn(|_| AtomicU64::new(0)),
            hist_c: std::array::from_fn(|_| AtomicU64::new(0)),
            hist_n: AtomicU64::new(0),
            eq_on: AtomicBool::new(false),
            eq_gains: std::array::from_fn(|_| AtomicU32::new(0f32.to_bits())),
            eq_gen: AtomicU64::new(0),
            levels: std::array::from_fn(|_| AtomicU32::new(0f32.to_bits())),
        }
    }
}

pub struct Output {
    stream: cpal::Stream,
    pub prod: HeapProd<f32>,
    pub rate: u32,
}

#[derive(Serialize, Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub default: bool,
}

pub fn list_devices() -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let default_id = host.default_output_device().and_then(|d| d.id().ok()).map(|i| i.to_string());
    let Ok(devices) = host.output_devices() else { return vec![] };
    devices
        .filter_map(|d| {
            let id = d.id().ok()?.to_string();
            let name = d.description().ok().map(|x| x.name().to_string()).unwrap_or_else(|| id.clone());
            Some(DeviceInfo { default: Some(&id) == default_id.as_ref(), id, name })
        })
        .collect()
}

impl Output {
    /// Freezes playback in the sound server (audio already buffered stops at
    /// once instead of playing out). Returns false if the backend can't.
    pub fn cork(&self) -> bool {
        self.stream.pause().is_ok()
    }
    pub fn uncork(&self) {
        let _ = self.stream.play();
    }
}

pub fn open(device_id: Option<&str>, shared: Arc<Shared>) -> Result<Output, String> {
    let host = cpal::default_host();
    let wanted = device_id.and_then(|id| id.parse::<cpal::DeviceId>().ok());
    let device = wanted
        .and_then(|id| host.output_devices().ok()?.find(|d| d.id().ok().as_ref() == Some(&id)))
        .or_else(|| host.default_output_device())
        .ok_or_else(|| "no audio output device".to_string())?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let mut config = supported.config();
    let rate = config.sample_rate;
    let channels = config.channels as usize;

    // Ask for a small device buffer. Left at the default, PulseAudio/PipeWire
    // buffer ~2 s, so pause/seek feel sluggish and what you hear trails the UI.
    let fixed = match supported.buffer_size() {
        SupportedBufferSize::Range { min, max } => Some((rate * DEVICE_BUFFER_MS / 1000).clamp(*min, *max)),
        _ => None,
    };

    let attempt = |config: &StreamConfig, shared: Arc<Shared>| -> Result<(cpal::Stream, HeapProd<f32>), String> {
        let cap = (rate as usize * 2 * RING_MS / 1000).max(8192);
        let (prod, cons) = HeapRb::<f32>::new(cap).split();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, cons, shared, channels),
            SampleFormat::I16 => build::<i16>(&device, config, cons, shared, channels),
            SampleFormat::U16 => build::<u16>(&device, config, cons, shared, channels),
            SampleFormat::I32 => build::<i32>(&device, config, cons, shared, channels),
            SampleFormat::F64 => build::<f64>(&device, config, cons, shared, channels),
            other => Err(format!("unsupported device sample format {other:?}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((stream, prod))
    };

    let built = match fixed {
        Some(frames) => {
            config.buffer_size = BufferSize::Fixed(frames);
            attempt(&config, shared.clone()).or_else(|e| {
                eprintln!("[resonance] low-latency buffer refused ({e}); using the device default");
                config.buffer_size = BufferSize::Default;
                attempt(&config, shared.clone())
            })
        }
        None => attempt(&config, shared.clone()),
    };
    let (stream, prod) = built?;
    Ok(Output { stream, prod, rate })
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut cons: HeapCons<f32>,
    shared: Arc<Shared>,
    channels: usize,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let mut scratch = vec![0f32; 16384];
    let mut gain = 0f32;
    let mut seen_gen = shared.flush_gen.load(Ordering::Acquire);
    // one-pole smoothing, ~8 ms time constant
    let coef = 1.0 - (-1.0 / (0.008 * config.sample_rate as f32)).exp();
    let rate_f = config.sample_rate as f64;
    let err_shared = shared.clone();
    let mut eq = super::eq::Eq::new();
    // one-pole low-passes at 150 Hz, 600 Hz and 3 kHz split the signal into bands
    let pole = |f: f32| 1.0 - (-std::f32::consts::TAU * f / config.sample_rate as f32).exp();
    let (k1, k2, k3) = (pole(150.), pole(600.), pole(3000.));
    let mut lp = [0f32; 3];
    let mut eq_seen = u64::MAX;
    device
        .build_output_stream::<T, _, _>(
            config.clone(),
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                let g = shared.flush_gen.load(Ordering::Acquire);
                if g != seen_gen {
                    cons.clear();
                    seen_gen = g;
                    shared.flush_ack.store(g, Ordering::Release);
                }
                let paused = shared.paused.load(Ordering::Relaxed);
                let target = if paused { 0.0 } else { f32::from_bits(shared.volume.load(Ordering::Relaxed)) };
                let frames = data.len() / channels.max(1);
                let ts = info.timestamp();
                let delay_frames = (ts.playback.duration_since(ts.callback).as_secs_f64() * rate_f).round() as u64;
                // records this callback in the device-clock history (no allocation, no locks)
                let record = |got: u64| {
                    let consumed = shared.consumed.fetch_add(got, Ordering::Relaxed) + got;
                    let written = shared.written.fetch_add(frames as u64, Ordering::Relaxed) + frames as u64;
                    let n = shared.hist_n.load(Ordering::Relaxed);
                    let idx = (n as usize) % HIST;
                    shared.hist_w[idx].store(written, Ordering::Relaxed);
                    shared.hist_c[idx].store(consumed, Ordering::Relaxed);
                    shared.hist_n.store(n + 1, Ordering::Release);
                    // the start of this block is heard `delay` from now
                    shared.audible_dev.store((written - frames as u64).saturating_sub(delay_frames), Ordering::Release);
                };
                if paused && gain < 1e-4 {
                    for l in &shared.levels {
                        l.store(0f32.to_bits(), Ordering::Relaxed);
                    }
                    gain = 0.0;
                    data.iter_mut().for_each(|s| *s = T::EQUILIBRIUM);
                    record(0);
                    return;
                }
                let need = frames * 2;
                if scratch.len() < need {
                    scratch.resize(need, 0.0);
                }
                let got = cons.pop_slice(&mut scratch[..need]) / 2;
                scratch[got * 2..need].iter_mut().for_each(|x| *x = 0.0);
                record(got as u64);
                let eg = shared.eq_gen.load(Ordering::Acquire);
                if eg != eq_seen {
                    eq_seen = eg;
                    let gains: [f32; 10] = std::array::from_fn(|i| f32::from_bits(shared.eq_gains[i].load(Ordering::Relaxed)));
                    eq.set(shared.eq_on.load(Ordering::Relaxed), &gains, rate_f as f32);
                }
                if eq.on {
                    for f in 0..frames {
                        let (l, r) = eq.process(scratch[2 * f], scratch[2 * f + 1]);
                        scratch[2 * f] = l;
                        scratch[2 * f + 1] = r;
                    }
                }
                // band loudness for the playing-bars (cheap: three one-pole filters)
                let mut sum = [0f32; 4];
                for f in 0..frames {
                    let x = (scratch[2 * f] + scratch[2 * f + 1]) * 0.5;
                    lp[0] += (x - lp[0]) * k1;
                    lp[1] += (x - lp[1]) * k2;
                    lp[2] += (x - lp[2]) * k3;
                    let b = [lp[0], lp[1] - lp[0], lp[2] - lp[1], x - lp[2]];
                    for k in 0..4 {
                        sum[k] += b[k] * b[k];
                    }
                }
                let n = frames.max(1) as f32;
                for k in 0..4 {
                    shared.levels[k].store((sum[k] / n).sqrt().to_bits(), Ordering::Relaxed);
                }
                for f in 0..frames {
                    gain += (target - gain) * coef;
                    let l = scratch[2 * f] * gain;
                    let r = scratch[2 * f + 1] * gain;
                    let base = f * channels;
                    if channels == 1 {
                        data[base] = T::from_sample((l + r) * 0.5);
                    } else {
                        data[base] = T::from_sample(l);
                        data[base + 1] = T::from_sample(r);
                        for c in 2..channels {
                            data[base + c] = T::EQUILIBRIUM;
                        }
                    }
                }
            },
            move |e| {
                eprintln!("[resonance] audio stream error: {e}");
                err_shared.stream_error.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::traits::{Observer, Producer};

    /// Opens the real default device at zero volume (silent) and checks the
    /// callback consumes frames at the device rate and stops when paused.
    #[test]
    #[ignore = "uses the audio device; run with --ignored"]
    fn device_consumes_frames_and_pauses() {
        let shared = Arc::new(Shared::new());
        shared.volume.store(0f32.to_bits(), Ordering::Relaxed);
        shared.paused.store(false, Ordering::Relaxed);
        let mut out = open(None, shared.clone()).expect("open default device");
        let rate = out.rate as u64;
        let t0 = std::time::Instant::now();
        let silence = vec![0f32; 4096];
        while t0.elapsed() < std::time::Duration::from_millis(1000) {
            let n = (out.prod.vacant_len() / 2 * 2).min(silence.len());
            out.prod.push_slice(&silence[..n]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let played = shared.consumed.load(Ordering::Relaxed);
        let behind = shared.written.load(Ordering::Relaxed).saturating_sub(shared.audible_dev.load(Ordering::Relaxed));
        let latency_ms = behind as f64 / rate as f64 * 1000.0;
        println!("device rate {rate} Hz, consumed {played} frames in ~1s, output delay ≈ {latency_ms:.0} ms");
        assert!(latency_ms < 600.0, "output delay {latency_ms:.0} ms: the low-latency buffer wasn't applied");
        // the position shown lags what was handed over by exactly the audible delay
        let lag_ms = played.saturating_sub(shared.heard()) as f64 / rate as f64 * 1000.0;
        println!("position trails the handed-over audio by {lag_ms:.0} ms (device delay {latency_ms:.0} ms)");
        assert!((lag_ms - latency_ms).abs() < 150.0, "heard() lags by {lag_ms:.0} ms but the device delay is {latency_ms:.0} ms");
        assert!(played as f64 > rate as f64 * 0.7 && (played as f64) < rate as f64 * 1.3, "consumed {played} at {rate} Hz");

        shared.paused.store(true, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(150)); // let the fade-out finish
        let before = shared.consumed.load(Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let after = shared.consumed.load(Ordering::Relaxed);
        assert_eq!(before, after, "frames consumed while paused");
    }

    /// Prints the output list the app shows (sound-server sinks when PipeWire/PulseAudio runs).
    #[test]
    #[ignore = "queries the system's audio devices; run with --ignored"]
    fn lists_real_outputs_only() {
        let host = cpal::default_host();
        let devices = list_devices();
        println!("host: {:?}", host.id());
        for d in &devices {
            println!("  {}{}  [{}]", d.name, if d.default { " (default)" } else { "" }, d.id);
        }
        assert!(!devices.is_empty(), "no outputs found");
        assert!(devices.len() < 12, "{} outputs listed: low-level ALSA variants are leaking through", devices.len());
    }
}
