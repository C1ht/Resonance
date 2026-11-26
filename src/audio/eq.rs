//! 10-band graphic equalizer, run in the output callback so changes are heard
//! at once (not after the ring buffer drains). Shelves at the ends, peaking
//! filters in between (RBJ cookbook biquads, transposed direct form II).
//! Boosts lower a preamp by the same amount, so turning bands up never clips.

pub const BANDS: [f32; 10] = [31., 62., 125., 250., 500., 1000., 2000., 4000., 8000., 16000.];
/// Gain range of each band, dB.
pub const MAX_DB: f32 = 12.;

/// Named starting points (dB per band).
pub const PRESETS: [(&str, [f32; 10]); 9] = [
    ("Flat", [0.; 10]),
    ("Bass boost", [6., 5., 4., 2., 0., 0., 0., 0., 0., 0.]),
    ("Bass reducer", [-6., -5., -4., -2., 0., 0., 0., 0., 0., 0.]),
    ("Treble boost", [0., 0., 0., 0., 0., 1., 2., 4., 5., 6.]),
    ("Vocal", [-2., -2., -1., 1., 3., 4., 3., 1., 0., -1.]),
    ("Rock", [4., 3., 2., 0., -1., -1., 1., 2., 3., 4.]),
    ("Pop", [-1., 1., 3., 4., 3., 0., -1., -1., 1., 2.]),
    ("Electronic", [5., 4., 1., 0., -2., 1., 0., 1., 4., 5.]),
    ("Acoustic", [3., 3., 2., 1., 1., 1., 2., 3., 2., 2.]),
];

#[derive(Clone, Copy, Default)]
struct Coefs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

#[derive(Clone, Copy)]
enum Kind {
    LowShelf,
    Peak,
    HighShelf,
}

fn design(kind: Kind, f0: f32, db: f32, rate: f32) -> Coefs {
    let f0 = f0.min(rate * 0.45);
    let a = 10f32.powf(db / 40.);
    let w0 = std::f32::consts::TAU * f0 / rate;
    let (sn, cs) = w0.sin_cos();
    let (b0, b1, b2, a0, a1, a2) = match kind {
        Kind::Peak => {
            let alpha = sn / (2. * 1.41); // Q ≈ one octave
            (1. + alpha * a, -2. * cs, 1. - alpha * a, 1. + alpha / a, -2. * cs, 1. - alpha / a)
        }
        Kind::LowShelf | Kind::HighShelf => {
            let alpha = sn / 2. * std::f32::consts::SQRT_2; // shelf slope 1
            let k = 2. * a.sqrt() * alpha;
            if matches!(kind, Kind::LowShelf) {
                (
                    a * ((a + 1.) - (a - 1.) * cs + k),
                    2. * a * ((a - 1.) - (a + 1.) * cs),
                    a * ((a + 1.) - (a - 1.) * cs - k),
                    (a + 1.) + (a - 1.) * cs + k,
                    -2. * ((a - 1.) + (a + 1.) * cs),
                    (a + 1.) + (a - 1.) * cs - k,
                )
            } else {
                (
                    a * ((a + 1.) + (a - 1.) * cs + k),
                    -2. * a * ((a - 1.) + (a + 1.) * cs),
                    a * ((a + 1.) + (a - 1.) * cs - k),
                    (a + 1.) - (a - 1.) * cs + k,
                    2. * ((a - 1.) - (a + 1.) * cs),
                    (a + 1.) - (a - 1.) * cs - k,
                )
            }
        }
    };
    Coefs { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
}

/// Filter state for stereo audio.
pub struct Eq {
    coefs: [Coefs; 10],
    active: [bool; 10],
    /// (z1, z2) per band per channel
    state: [[(f32, f32); 2]; 10],
    preamp: f32,
    pub on: bool,
}

impl Eq {
    pub fn new() -> Self {
        Self { coefs: [Coefs::default(); 10], active: [false; 10], state: [[(0., 0.); 2]; 10], preamp: 1., on: false }
    }

    /// Recomputes the filters; filter state is kept so changes don't click.
    pub fn set(&mut self, on: bool, gains: &[f32; 10], rate: f32) {
        self.on = on && gains.iter().any(|g| g.abs() > 0.05);
        for (i, &g) in gains.iter().enumerate() {
            let kind = match i {
                0 => Kind::LowShelf,
                9 => Kind::HighShelf,
                _ => Kind::Peak,
            };
            self.active[i] = g.abs() > 0.05;
            self.coefs[i] = design(kind, BANDS[i], g.clamp(-MAX_DB, MAX_DB), rate);
            if !self.active[i] {
                self.state[i] = [(0., 0.); 2];
            }
        }
        let boost = gains.iter().cloned().fold(0f32, f32::max).max(0.);
        self.preamp = 10f32.powf(-boost / 20.);
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut x = [l * self.preamp, r * self.preamp];
        for i in 0..10 {
            if !self.active[i] {
                continue;
            }
            let c = self.coefs[i];
            for (ch, v) in x.iter_mut().enumerate() {
                let (z1, z2) = self.state[i][ch];
                let y = c.b0 * *v + z1;
                self.state[i][ch] = (c.b1 * *v - c.a1 * y + z2, c.b2 * *v - c.a2 * y);
                *v = y;
            }
        }
        (x[0], x[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steady-state gain of the whole chain at frequency `f`.
    fn response(eq: &mut Eq, f: f32, rate: f32) -> f32 {
        let mut peak = 0f32;
        let n = (rate * 0.5) as usize;
        for k in 0..n {
            let s = (std::f32::consts::TAU * f * k as f32 / rate).sin();
            let (y, _) = eq.process(s, s);
            if k > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn bands_boost_their_frequency_and_flat_is_transparent() {
        let rate = 48_000.;
        let mut eq = Eq::new();
        eq.set(true, &[0.; 10], rate);
        assert!((response(&mut eq, 1000., rate) - 1.).abs() < 0.01);
        let mut g = [0.; 10];
        g[5] = 6.; // +6 dB at 1 kHz, preamp -6 dB
        eq.set(true, &g, rate);
        let at = response(&mut eq, 1000., rate);
        let away = response(&mut eq, 8000., rate);
        assert!((at - 1.).abs() < 0.05, "1 kHz after preamp: {at}");
        assert!(away < 0.6, "8 kHz should sit ~6 dB lower: {away}");
    }
}
