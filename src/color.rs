//! OKLCH colour helpers. Every colour in the app is defined (and mixed) in
//! OKLCH: perceptually even lightness, and hue stays put when lightening or
//! darkening, unlike HSL. GPUI stores `Hsla`, so these convert at the edge.

use gpui::{Hsla, Rgba};

/// OKLCH colour: lightness 0..1, chroma (0..~0.37), hue in degrees, alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
    pub a: f32,
}

/// `oklch(l c h)`, opaque.
pub fn oklch(l: f32, c: f32, h: f32) -> Hsla {
    Oklch { l, c, h, a: 1. }.into()
}

/// `oklch(l c h / a)`.
pub fn oklcha(l: f32, c: f32, h: f32, a: f32) -> Hsla {
    Oklch { l, c, h, a }.into()
}

fn to_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn from_lin(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 }
}

/// OKLab → linear sRGB (may fall outside 0..1).
fn lab_to_lin(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ]
}

impl Oklch {
    fn lin(&self, c: f32) -> [f32; 3] {
        let (s, co) = self.h.to_radians().sin_cos();
        lab_to_lin(self.l, c * co, c * s)
    }

    /// Converts to sRGB, lowering chroma until it fits the gamut (keeps
    /// lightness and hue, as CSS gamut mapping does).
    pub fn to_rgba(self) -> Rgba {
        let inside = |v: [f32; 3]| v.iter().all(|x| (-1e-4..=1. + 1e-4).contains(x));
        let mut c = self.c.max(0.);
        if !inside(self.lin(c)) {
            let (mut lo, mut hi) = (0., c);
            for _ in 0..18 {
                let mid = (lo + hi) / 2.;
                if inside(self.lin(mid)) { lo = mid } else { hi = mid }
            }
            c = lo;
        }
        let [r, g, b] = self.lin(c).map(|v| from_lin(v.clamp(0., 1.)));
        Rgba { r, g, b, a: self.a }
    }

    pub fn from_hsla(c: Hsla) -> Self {
        let rgb = c.to_rgb();
        let (r, g, b) = (to_lin(rgb.r), to_lin(rgb.g), to_lin(rgb.b));
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        let ll = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
        let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let bb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        let c = (a * a + bb * bb).sqrt();
        let h = if c < 1e-4 { 0. } else { bb.atan2(a).to_degrees().rem_euclid(360.) };
        Self { l: ll, c, h, a: rgb.a }
    }

    pub fn with_l(self, l: f32) -> Self {
        Self { l, ..self }
    }

    pub fn with_c(self, c: f32) -> Self {
        Self { c, ..self }
    }

    pub fn with_a(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

impl From<Oklch> for Hsla {
    fn from(c: Oklch) -> Self {
        c.to_rgba().into()
    }
}

/// Reads any colour as OKLCH.
pub fn lch(c: Hsla) -> Oklch {
    Oklch::from_hsla(c)
}

/// Mixes two colours in OKLCH (`color-mix(in oklch, …)`): hue takes the
/// shorter way round; a grey end borrows the other end's hue.
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (x, y) = (lch(a), lch(b));
    let (mut hx, mut hy) = (x.h, y.h);
    if x.c < 0.002 {
        hx = hy;
    }
    if y.c < 0.002 {
        hy = hx;
    }
    let mut dh = hy - hx;
    if dh > 180. {
        dh -= 360.;
    } else if dh < -180. {
        dh += 360.;
    }
    Oklch { l: x.l + (y.l - x.l) * t, c: x.c + (y.c - x.c) * t, h: (hx + dh * t).rem_euclid(360.), a: x.a + (y.a - x.a) * t }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_srgb() {
        let accent = oklch(0.707, 0.186, 32.6);
        let back = lch(accent);
        assert!((back.l - 0.707).abs() < 0.002 && (back.c - 0.186).abs() < 0.003 && (back.h - 32.6).abs() < 0.5, "{back:?}");
        let rgb = accent.to_rgb();
        assert!((rgb.r - 1.).abs() < 0.01 && (rgb.g - 0.42).abs() < 0.01, "{rgb:?}"); // ≈ #ff6b4f
    }

    #[test]
    fn maps_out_of_gamut_by_chroma() {
        let c = Oklch { l: 0.7, c: 0.5, h: 150., a: 1. }.to_rgba();
        assert!([c.r, c.g, c.b].iter().all(|v| (0. ..=1.).contains(v)));
    }

    #[test]
    fn mixes_the_short_way_round() {
        let m = lch(mix(oklch(0.6, 0.15, 350.), oklch(0.6, 0.15, 10.), 0.5));
        assert!(m.h < 5. || m.h > 355., "{m:?}");
    }
}
