//! Full-window Now Playing: big cover over a backdrop tinted by the cover's
//! colours, transport controls, and Lyrics / Up next tabs.

use gpui::{
    BoxShadow, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, linear_color_stop, linear_gradient, point, prelude::*, px,
};

use crate::palette::{self, Palette};
use std::time::Instant;

/// Three blurred cover layers (see `palette::aura`).
type Aura = [std::sync::Arc<gpui::RenderImage>; 3];
use crate::player::{Player, PlayerEvent, Repeat};
use crate::state::{self, Route};
use crate::theme::theme;
use crate::ui::kit::{cover, fmt_time, icon, icon_btn};
use crate::ui::lyrics_view::LyricsView;
use crate::ui::player_bar::{SliderState, slider};
use crate::ui::queue::QueuePanel;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NpTab {
    /// cover and controls on their own (narrow windows); wide windows show
    /// them beside lyrics, so there it means Lyrics
    Playing,
    Lyrics,
    Queue,
}

pub enum NpEvent {
    Close,
}

impl gpui::EventEmitter<NpEvent> for NowPlaying {}

pub struct NowPlaying {
    pub tab: NpTab,
    lyrics: Entity<LyricsView>,
    queue: Entity<QueuePanel>,
    palette: Option<Palette>,
    /// cover id and theme the palette/aura were made for
    palette_for: Option<(String, bool)>,
    /// moving background: current layers (since when) and the ones fading out
    aura: Option<(Aura, Instant)>,
    aura_prev: Option<Aura>,
    /// background drift clock: advances only while playing
    drift: f32,
    drift_at: Option<Instant>,
    seek: SliderState,
    vol: SliderState,
}

impl NowPlaying {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&player, |this, _, ev: &PlayerEvent, cx| {
            if matches!(ev, PlayerEvent::Track) {
                this.load_palette(cx);
            }
        })
        .detach();
        let mut np = Self {
            tab: NpTab::Lyrics,
            lyrics: cx.new(LyricsView::new),
            queue: cx.new(|cx| QueuePanel::embedded(cx)),
            palette: None,
            palette_for: None,
            aura: None,
            aura_prev: None,
            drift: 0.,
            drift_at: None,
            seek: SliderState::default(),
            vol: SliderState::default(),
        };
        np.load_palette(cx);
        np
    }

    fn load_palette(&mut self, cx: &mut Context<Self>) {
        let Some(art) = state::player(cx).read(cx).current().and_then(|s| s.cover_art.clone()) else { return };
        let dark = theme(cx).dark;
        let key = (art.clone(), dark);
        if self.palette_for.as_ref() == Some(&key) {
            return;
        }
        self.palette_for = Some(key.clone());
        state::fetch(
            cx,
            move |c| {
                let bytes = c.bytes(&c.cover_url(&art, 96))?;
                // debug: the mock server's SVG covers can't be decoded
                #[cfg(debug_assertions)]
                let bytes = std::env::var("RESONANCE_FAKE_COVER").ok().and_then(|f| std::fs::read(f).ok()).unwrap_or(bytes);
                let pal = palette::from_image_bytes(&bytes).ok_or_else(|| anyhow::anyhow!("undecodable cover"))?;
                Ok((pal, palette::aura(&bytes, dark)))
            },
            move |this: &mut Self, res, cx| {
                if this.palette_for.as_ref() != Some(&key) {
                    return; // the song or theme changed meanwhile
                }
                if let Ok((p, aura)) = res {
                    this.palette = Some(p);
                    if let Some(layers) = aura {
                        // a set still fading out (quick skips, or songs that changed while
                        // Now Playing was closed) would be overwritten and its textures leaked
                        if let Some(prev) = this.aura_prev.take() {
                            for img in prev {
                                cx.drop_image(img, None);
                            }
                        }
                        // the old layers fade out under the new ones
                        if let Some((old, _)) = this.aura.take() {
                            this.aura_prev = Some(old);
                        }
                        this.aura = Some((layers, Instant::now()));
                    }
                    cx.notify();
                }
            },
        );
    }

    /// Apple-Music-style background: blurred copies of the cover drifting
    /// slowly over each other (only while playing), under a veil of the page
    /// colour so the text on top stays readable.
    fn aura_layers(&mut self, vw: f32, vh: f32, playing: bool, window: &mut Window) -> Option<gpui::Div> {
        let (cur, since) = self.aura.clone()?;
        let now = Instant::now();
        if playing {
            if let Some(at) = self.drift_at {
                self.drift += (now - at).as_secs_f32().min(0.1);
            }
            self.drift_at = Some(now);
        } else {
            self.drift_at = None;
        }
        let fade = (since.elapsed().as_secs_f32() / 1.4).min(1.);
        let fade = fade * fade * (3. - 2. * fade);
        if fade >= 1. {
            if let Some(old) = self.aura_prev.take() {
                for img in old {
                    let _ = window.drop_image(img);
                }
            }
        }
        if playing || fade < 1. {
            window.request_animation_frame();
        }
        let tau = self.drift;
        let side = vw.max(vh);
        // (scale, x, y, opacity) of each layer at time `tau`
        let path = |k: usize| -> (f32, f32, f32, f32) {
            let (s, c) = (f32::sin, f32::cos);
            match k {
                0 => (1.55 + 0.15 * s(tau / 9.), 0.10 * vw * s(tau / 11. + 1.), 0.09 * vh * c(tau / 13.), 1.),
                1 => (1.3 + 0.12 * c(tau / 12.), -0.09 * vw * c(tau / 8. + 2.), 0.11 * vh * s(tau / 10. + 0.5), 0.6),
                _ => (1.2 + 0.1 * s(tau / 14. + 3.), 0.12 * vw * c(tau / 15.), -0.1 * vh * s(tau / 9. + 4.), 0.45),
            }
        };
        let layer = |img: &std::sync::Arc<gpui::RenderImage>, k: usize, alpha: f32| {
            let (sc, dx, dy, o) = path(k);
            let size = side * sc;
            gpui::img(gpui::ImageSource::Render(img.clone()))
                .absolute()
                .left(px((vw - size) / 2. + dx))
                .top(px((vh - size) / 2. + dy))
                .size(px(size))
                .opacity(o * alpha)
        };
        let mut root = div().absolute().inset_0().overflow_hidden();
        if let Some(old) = &self.aura_prev {
            root = root.children(old.iter().enumerate().map(|(k, img)| layer(img, k, 1.)));
        }
        Some(root.children(cur.iter().enumerate().map(|(k, img)| layer(img, k, fade))))
    }
}

impl Render for NowPlaying {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if self.palette_for.as_ref().is_some_and(|(_, dark)| *dark != t.dark) {
            self.load_palette(cx); // theme changed: re-tone the background
        }
        // narrow windows: one column with a Playing tab; wide: cover beside lyrics.
        // The cover takes whatever the controls leave, in both directions.
        let (vw, vh) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let narrow = vw < 900.;
        // on ultrawide screens the two columns stay together in the middle
        let side_pad = if narrow { 16. } else { (vw * 0.05).clamp(28., 80.).max((vw - 2000.) / 2.) };
        let col_gap = (vw * 0.045).clamp(28., 72.);
        let art = if narrow {
            (vh - 64. - 24. - 330.).min(vw - side_pad * 2.).clamp(84., 440.)
        } else {
            (vh - 64. - 40. - 300.).min((vw - side_pad * 2. - col_gap) * 0.42).clamp(96., 460.)
        };
        // controls need ~300px even when a short window shrinks the cover
        let col_w = if narrow { (vw - side_pad * 2.).min(440.) } else { art.max(300.) };
        let tab = if !narrow && self.tab == NpTab::Playing { NpTab::Lyrics } else { self.tab };
        let player = state::player(cx);
        let p: &Player = player.read(cx);
        let radio = p.radio.clone();
        let song = p.current().cloned().filter(|_| radio.is_none());
        let np_badge = song.as_ref().map(|s| crate::ui::quality::song_badge(s, p.stream.as_ref()));
        let (dur, pos, playing, shuffle, repeat, volume, muted) = (p.duration, p.live_position(), p.playing, p.shuffle, p.repeat, p.volume, p.muted);
        let shown_pos = self.seek.dragging().map(|f| f as f64 * dur).unwrap_or(pos);

        // backdrop tinted by the cover
        let (accent, base) = match self.palette {
            Some(pal) => (pal.accent, pal.base),
            None => (t.text_3, t.panel_2), // neutral until the cover's colours are known
        };
        // cover colours toned for the backdrop, in OKLCH (hue kept, lightness capped)
        let tone = |c: gpui::Hsla, l: f32, a: f32| {
            let k = crate::color::lch(c);
            let l = if t.dark { (k.l * 0.62).min(l + 0.1) } else { (k.l * 0.35 + 0.62).max(l + 0.3) };
            gpui::Hsla::from(k.with_l(l).with_c(k.c * 0.9).with_a(a))
        };
        let glows = div()
            .absolute()
            .inset_0()
            .bg(t.bg)
            .child(
                div().absolute().inset_0().bg(linear_gradient(180., linear_color_stop(tone(base, 0.32, 0.95), 0.), linear_color_stop(t.bg, 1.))
                    .color_space(gpui::ColorSpace::Oklab)),
            )
            .child(
                // soft glows: big blurred shadows of the accent colour
                div().absolute().top(px(-120.)).left(px(-80.)).size(px(520.)).rounded_full().shadow(vec![BoxShadow {
                    color: tone(accent, 0.45, 0.55),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(260.),
                    spread_radius: px(40.),
                    inset: false,
                }]),
            )
            .child(div().absolute().bottom(px(-160.)).right(px(-60.)).size(px(560.)).rounded_full().shadow(vec![BoxShadow {
                color: tone(base, 0.4, 0.45),
                offset: point(px(0.), px(0.)),
                blur_radius: px(280.),
                spread_radius: px(40.),
                inset: false,
            }]));

        let aura = self.aura_layers(vw, vh, playing, window);
        let backdrop = match aura {
            // a veil of the page colour keeps text readable, deepest at the bottom (controls)
            Some(layers) => div().absolute().inset_0().bg(t.bg).child(layers).child(
                div().absolute().inset_0().bg(linear_gradient(
                    180.,
                    linear_color_stop(t.bg.opacity(if t.dark { 0.12 } else { 0.18 }), 0.),
                    linear_color_stop(t.bg.opacity(if t.dark { 0.42 } else { 0.5 }), 1.),
                )
                .color_space(gpui::ColorSpace::Oklab)),
            ),
            None => glows,
        };

        let tab_btn = |id: &'static str, label: &'static str, tab: NpTab, cur: NpTab, cx: &mut Context<Self>| {
            let on = tab == cur;
            div()
                .id(id)
                .px(px(if narrow { 12. } else { 16. }))
                .h(px(32.))
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if on { t.text } else { t.text_2 })
                .when(on, |d| d.bg(t.secondary_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
                .child(label)
        };

        let top = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .h(px(64.))
            .px(px(20.))
            .flex_none()
            .child(div().absolute().left(px(if narrow { 8. } else { 20. })).child(icon_btn(
                "np-close",
                "chevron-down",
                22.,
                t.text,
                &t,
                cx.listener(|_, _, _, cx| cx.emit(NpEvent::Close)),
            )))
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .p(px(4.))
                    .rounded_full()
                    .bg(t.input_bg)
                    .when(narrow, |d| d.child(tab_btn("np-tab-playing", "Playing", NpTab::Playing, tab, cx)))
                    .child(tab_btn("np-tab-lyrics", "Lyrics", NpTab::Lyrics, tab, cx))
                    .child(tab_btn("np-tab-queue", "Up next", NpTab::Queue, tab, cx)),
            );

        let ctl = |id: &'static str, name: &'static str, on: bool, size: f32, f: fn(&mut Player, &mut Context<Player>)| {
            icon_btn(id, name, size, if on { t.accent } else { t.text }, &t, move |_, _, cx| state::player(cx).update(cx, |p, cx| f(p, cx)))
        };
        let seek_frac = if dur > 0. { (pos / dur) as f32 } else { 0. };
        self.seek.set_tip_secs(Some(dur));
        let short = vh < 620.;
        let left = div()
            .w(px(col_w))
            .flex_none()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(if short { 12. } else { 22. }))
            .when_some(radio.clone(), |d, r| {
                d.child(
                    div()
                        .size(px(art))
                        .self_center()
                        .rounded(px(14.))
                        .bg(t.panel_2)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("radio", 96., t.text_3)),
                )
                .child(
                    div()
                        .child(div().text_size(px(26.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(r.name.clone()))
                        .child(div().text_size(px(17.)).text_color(t.text_2).child("Internet radio · live")),
                )
            })
            .when_some(song.clone(), |d, s| {
                let starred = state::starred(&s.id, &s.starred, cx);
                let (id, album) = (s.id.clone(), s.album_id.clone());
                d.child(
                    div()
                        .size(px(art))
                        .self_center()
                        .rounded(px(14.))
                        .shadow(vec![BoxShadow {
                            color: gpui::black().opacity(0.45),
                            offset: point(px(0.), px(18.)),
                            blur_radius: px(50.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .child(cover(s.cover_art.as_deref(), 800, 14., cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_start()
                                .child(
                                    div()
                                        .id("np-big-title")
                                        .max_w_full()
                                        .text_size(px(26.))
                                        .font_weight(gpui::FontWeight::EXTRA_BOLD)
                                        .truncate()
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            if let Some(a) = &album {
                                                state::navigate(Route::Album(a.clone()), cx);
                                                cx.emit(NpEvent::Close);
                                            }
                                        }))
                                        .child(s.title.clone()),
                                )
                                // each artist its own link (navigating closes Now Playing)
                                .child(div().max_w_full().flex().child(crate::ui::kit::artist_links("np-big-artist", &s, 17., t.text_2)))
                                .child(div().mt(px(6.)).ml(px(-7.)).flex().child(crate::ui::quality::badge(
                                    "np-quality",
                                    np_badge.clone(),
                                    true,
                                    cx,
                                ))),
                        )
                        .child(icon_btn(
                            "np-heart",
                            if starred { "heart-fill" } else { "heart" },
                            22.,
                            if starred { t.accent } else { t.text_2 },
                            &t,
                            move |_, _, cx| state::set_starred(id.clone(), !starred, cx),
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().flex().child(slider("np-seek", seek_frac, &self.seek, t.text, t.track, |f, done, _, cx| {
                        if done {
                            state::player(cx).update(cx, |p, cx| p.seek(f as f64 * p.duration, cx));
                        }
                    })))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(t.text_2)
                            .child(fmt_time(shown_pos))
                            .child(format!("-{}", fmt_time((dur - shown_pos).max(0.)))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ctl("np-shuffle", "shuffle", shuffle, 20., Player::toggle_shuffle))
                    .child(ctl("np-prev", "prev", false, 26., Player::prev))
                    .child(
                        div()
                            .id("np-play")
                            .size(px(64.))
                            .rounded_full()
                            .bg(t.primary_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .child(crate::ui::kit::swap_icon("np-play", if playing { "pause" } else { "play" }, 26., t.primary_fg))
                            .on_click(|_, _, cx| state::player(cx).update(cx, |p, cx| p.toggle(cx))),
                    )
                    .child(ctl("np-next", "next", false, 26., Player::next))
                    .child(ctl(
                        "np-repeat",
                        if repeat == Repeat::One { "repeat-one" } else { "repeat" },
                        repeat != Repeat::Off,
                        20.,
                        Player::cycle_repeat,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    // the small speaker mutes, the big one turns it all the way up
                    .child(
                        icon_btn(
                            "np-mute",
                            if muted || volume <= 0.001 { "volume-mute" } else { "volume-low" },
                            16.,
                            if muted { t.accent } else { t.text_2 },
                            &t,
                            |_, _, cx| state::player(cx).update(cx, |p, cx| p.toggle_mute(cx)),
                        )
                        .size(px(28.)),
                    )
                    .child(div().flex_1().flex().child(slider("np-vol", volume, &self.vol, t.text, t.track, |f, _, _, cx| {
                        state::player(cx).update(cx, |p, cx| p.set_volume(f, cx));
                    })))
                    .child(
                        icon_btn("np-max", "volume", 16., t.text_2, &t, |_, _, cx| {
                            state::player(cx).update(cx, |p, cx| {
                                if p.muted {
                                    p.toggle_mute(cx);
                                }
                                p.set_volume(1., cx)
                            })
                        })
                        .size(px(28.)),
                    ),
            );

        let right = div().flex_1().min_w_0().h_full().child(match tab {
            NpTab::Lyrics | NpTab::Playing => self.lyrics.clone().into_any_element(),
            NpTab::Queue => div().size_full().max_w(px(640.)).child(self.queue.clone()).into_any_element(),
        });
        let body = if narrow && tab == NpTab::Playing {
            div().flex_1().min_h_0().flex().justify_center().px(px(side_pad)).pb(px(24.)).child(left)
        } else if narrow {
            div().flex_1().min_h_0().flex().px(px(side_pad)).pb(px(16.)).child(right)
        } else {
            div().flex_1().min_h_0().flex().gap(px(col_gap)).px(px(side_pad)).pb(px(40.)).child(left).child(right)
        };

        div()
            .id("now-playing")
            .occlude()
            .absolute()
            .inset_0()
            .text_color(t.text)
            .child(backdrop)
            .child(div().relative().size_full().flex().flex_col().child(top).child(body))
    }
}
