//! Picks the colours of an album cover for the Now Playing background:
//! the dominant vivid hue (accent) and the overall tone (base).

use gpui::{Hsla, Rgba};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub accent: Hsla,
    pub base: Hsla,
}

/// Decodes a (small) cover image and extracts its palette.
pub fn from_image_bytes(bytes: &[u8]) -> Option<Palette> {
    let img = image::load_from_memory(bytes).ok()?.thumbnail(48, 48).to_rgb8();
    let mut bins = [(0f32, 0f32, 0f32, 0f32); 12]; // r, g, b, weight per hue bin
    let (mut tr, mut tg, mut tb, mut n) = (0f32, 0f32, 0f32, 0f32);
    for p in img.pixels() {
        let [r, g, b] = p.0.map(|c| c as f32 / 255.);
        tr += r;
        tg += g;
        tb += b;
        n += 1.;
        let k = crate::color::lch(Rgba { r, g, b, a: 1. }.into());
        // vivid, mid-bright pixels define the accent (OKLCH chroma, lightness)
        let w = (k.c / 0.2).min(1.) * (1. - (k.l - 0.62).abs() * 2.2).max(0.);
        if w < 0.05 {
            continue;
        }
        let bin = ((k.h / 30.) as usize).min(11);
        let e = &mut bins[bin];
        e.0 += r * w;
        e.1 += g * w;
        e.2 += b * w;
        e.3 += w;
    }
    if n == 0. {
        return None;
    }
    let base: Hsla = Rgba { r: tr / n, g: tg / n, b: tb / n, a: 1. }.into();
    let best = bins.iter().copied().max_by(|a, b| a.3.total_cmp(&b.3))?;
    let accent: Hsla = if best.3 > n * 0.02 { Rgba { r: best.0 / best.3, g: best.1 / best.3, b: best.2 / best.3, a: 1. }.into() } else { base };
    Some(Palette { accent, base })
}

thread_local! {
    /// cover id -> palette (None while loading or if the cover can't be decoded)
    static CACHE: std::cell::RefCell<std::collections::HashMap<String, Option<Palette>>> = Default::default();
}

/// A cover's palette, loaded once in the background and cached; `view` is
/// re-rendered when it arrives (pages are cached views).
pub fn cached(art: &str, view: gpui::EntityId, cx: &mut gpui::App) -> Option<Palette> {
    if let Some(v) = CACHE.with(|c| c.borrow().get(art).copied()) {
        return v;
    }
    CACHE.with(|c| c.borrow_mut().insert(art.to_string(), None));
    let id = art.to_string();
    crate::state::spawn_app_any(
        cx,
        move |c| {
            let p = c.bytes(&c.cover_url(&id, 96)).ok().and_then(|b| from_image_bytes(&b));
            // debug: the mock server's SVG covers can't be decoded; fake a colour
            #[cfg(debug_assertions)]
            let p = p.or_else(|| {
                std::env::var("RESONANCE_FAKE_PALETTE").ok().map(|_| {
                    let h = id.bytes().fold(7u32, |h, b| h.wrapping_mul(31) ^ b as u32) % 360;
                    let c = crate::color::oklch(0.6, 0.14, h as f32);
                    Palette { accent: c, base: c }
                })
            });
            p.map(|p| (id, p))
        },
        move |res, cx| {
            if let Some((id, p)) = res {
                CACHE.with(|c| c.borrow_mut().insert(id, Some(p)));
                cx.notify(view);
            }
        },
    );
    None
}

/// The colour a page header is tinted with: the cover's vivid hue (or its
/// overall tone), toned for the theme in OKLCH.
pub fn header_tint(p: &Palette, dark: bool) -> Hsla {
    let a = crate::color::lch(p.accent);
    let k = if a.c > 0.05 { a } else { crate::color::lch(p.base) };
    if dark { k.with_l(0.42).with_c(k.c.min(0.12)).into() } else { k.with_l(0.86).with_c(k.c.min(0.07)).into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_vivid_colour() {
        // mostly grey with a vivid blue block
        let mut img = image::RgbImage::from_pixel(32, 32, image::Rgb([120, 120, 120]));
        for x in 0..16 {
            for y in 0..16 {
                img.put_pixel(x, y, image::Rgb([30, 80, 220]));
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let p = from_image_bytes(&png).expect("palette");
        let hue = p.accent.h * 360.;
        assert!((200.0..240.0).contains(&hue), "accent hue {hue}");
        assert!(p.base.s < p.accent.s);
    }
}

/// Blurred, toned copies of a cover for the moving Now Playing background
/// (like Apple Music's): the cover as-is, turned round and mirrored, so the
/// three layers drifting over each other read as slowly flowing colour.
/// Colours are toned in OKLCH so lyrics stay readable: dark mode keeps them
/// dim, light mode keeps them pale, both a little more saturated.
pub fn aura(bytes: &[u8], dark: bool) -> Option<[std::sync::Arc<gpui::RenderImage>; 3]> {
    use image::imageops::{self, FilterType};
    let mut small = image::load_from_memory(bytes).ok()?.resize_exact(36, 36, FilterType::Triangle).to_rgba8();
    for p in small.pixels_mut() {
        let [r, g, b, _] = p.0.map(|c| c as f32 / 255.);
        let k = crate::color::lch(Rgba { r, g, b, a: 1. }.into());
        let l = if dark { 0.2 + k.l * 0.36 } else { 0.8 + k.l * 0.15 };
        let c = (k.c * 1.35).min(if dark { 0.16 } else { 0.09 });
        let o = crate::color::Oklch { l, c, h: k.h, a: 1. }.to_rgba();
        p.0 = [o.r, o.g, o.b, 1.].map(|v| (v * 255.).round().clamp(0., 255.) as u8);
    }
    let big = imageops::resize(&small, 200, 200, FilterType::CatmullRom);
    let soft = imageops::blur(&big, 16.);
    let layers = [imageops::rotate180(&soft), imageops::flip_horizontal(&soft), soft];
    let mut k = 0;
    Some(layers.map(|mut img| {
        let (w, h) = img.dimensions();
        for (x, y, p) in img.enumerate_pixels_mut() {
            p.0.swap(0, 2); // GPUI wants BGRA
            // the upper layers fade out towards their edges: soft blobs
            if k > 0 {
                let (u, v) = (x as f32 / w as f32 - 0.5, y as f32 / h as f32 - 0.5);
                let f = ((0.5 - (u * u + v * v).sqrt()) / 0.3).clamp(0., 1.);
                p.0[3] = (255. * f * f * (3. - 2. * f)) as u8;
            }
        }
        k += 1;
        std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(img)]))
    }))
}
