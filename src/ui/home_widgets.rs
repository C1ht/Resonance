//! Building blocks for the Home page: mix covers and cards, station cards,
//! quick-pick rows, decade and genre tiles.

use gpui::{
    AnyElement, App, ElementId, Hsla, IntoElement, ParentElement, Pixels, Styled, div, linear_color_stop, linear_gradient, prelude::*, px, relative,
};

use crate::api::Song;
use crate::recommend::Mix;
use crate::state::{self, Route};
use crate::stations::{self, Station};
use crate::theme::{Theme, theme};
use crate::ui::kit::{cover, fmt_time, icon};

/// A data colour given as 0xRRGGBB (station and mix tones).
pub fn tone(hex: u32) -> Hsla {
    gpui::Rgba { r: ((hex >> 16) & 0xff) as f32 / 255., g: ((hex >> 8) & 0xff) as f32 / 255., b: (hex & 0xff) as f32 / 255., a: 1. }.into()
}

/// 2×2 mosaic of a mix's covers (one big cover when there are fewer than 4).
/// Special mixes get a tinted title band along the bottom.
pub fn mix_cover(m: &Mix, size: Pixels, radius: f32, cx: &App) -> AnyElement {
    let r = px(radius);
    let mut root = div().relative().size(size).rounded(r).overflow_hidden();
    if m.covers.len() >= 4 {
        let half = size / 2.;
        let tile = |i: usize, cx: &App| div().size(half).child(crate::ui::kit::cover_corners(Some(&m.covers[i]), 200, i, radius, cx));
        root = root
            .flex()
            .flex_col()
            .child(div().flex().child(tile(0, cx)).child(tile(1, cx)))
            .child(div().flex().child(tile(2, cx)).child(tile(3, cx)));
    } else {
        root = root.child(cover(m.covers.first().map(String::as_str), 400, radius, cx));
    }
    if let (true, Some(t)) = (m.special, m.tone) {
        root = root.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(relative(0.34))
                .rounded_bl(r)
                .rounded_br(r)
                .bg(linear_gradient(180., linear_color_stop(tone(t).opacity(0.0), 0.), linear_color_stop(tone(t).opacity(0.94), 0.55))
                    .color_space(gpui::ColorSpace::Oklab))
                .flex()
                .items_end()
                .px(px(12.))
                .pb(px(10.))
                .text_color(gpui::white())
                .font_weight(gpui::FontWeight::EXTRA_BOLD)
                // half pixels only: GPUI keeps every glyph size it rasterises, and the card
                // width animates with the panels
                .text_size(px((f32::from(size) * 0.22).round() / 2.))
                .child(m.title.clone()),
        );
    }
    root.into_any_element()
}

fn play_fab(id: ElementId, t: &Theme, on_click: impl Fn(&mut App) + 'static) -> impl IntoElement {
    div()
        .id(id)
        .absolute()
        .right(px(9.))
        .bottom(px(9.))
        .size(px(42.))
        .rounded_full()
        .bg(t.primary_bg)
        .flex()
        .items_center()
        .justify_center()
        .shadow_lg()
        .invisible()
        .group_hover("card", |s| s.visible())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click(cx)
        })
        .child(icon("play", 17., t.primary_fg))
}

pub fn mix_card(m: &Mix, w: Pixels, cx: &App) -> AnyElement {
    let t = theme(cx);
    let id = m.id.clone();
    let songs = m.songs.clone();
    let title = m.title.clone();
    div()
        .id(ElementId::Name(format!("mix-{}", m.id).into()))
        .group("card")
        .flex_none()
        .w(w)
        .cursor_pointer()
        .on_click(move |_, _, cx| state::navigate(Route::Mix(id.clone()), cx))
        .child(div().relative().child(mix_cover(m, w, 8., cx)).child(play_fab(ElementId::Name(format!("mix-play-{}", m.id).into()), &t, move |cx| {
            let (s, n) = (songs.clone(), title.clone());
            state::player(cx).update(cx, |p, cx| p.play_songs(s, 0, Some(n), false, cx));
        })))
        .child(div().mt(px(9.)).text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).truncate().child(m.title.clone()))
        .child(div().text_size(px(13.5)).text_color(t.text_2).line_clamp(2).child(m.subtitle.clone()))
        .into_any_element()
}

/// A station tile: clicking plays it right away (or pauses/resumes it if it's the one playing).
pub fn station_card(st: &Station, w: Pixels, cx: &App) -> AnyElement {
    let t = theme(cx);
    let player = state::player(cx);
    let p = player.read(cx);
    let is_cur = p.station.as_deref() == Some(st.id.as_str());
    let playing = p.playing;
    let loading = stations::starting().as_deref() == Some(st.id.as_str());
    let (a, b) = (tone(st.tones.0), tone(st.tones.1));
    let name = if st.id == "st-you" { st.title.clone() } else { st.title.trim_end_matches(" Station").to_string() };
    let station = st.clone();
    div()
        .id(ElementId::Name(format!("station-{}", st.id).into()))
        .group("card")
        .flex_none()
        .w(w)
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            if is_cur {
                state::player(cx).update(cx, |p, cx| p.toggle(cx));
            } else {
                stations::play(station.clone(), cx);
            }
        })
        .child(
            div()
                .relative()
                .size(w)
                .rounded(px(8.))
                .overflow_hidden()
                .bg(linear_gradient(145., linear_color_stop(a, 0.), linear_color_stop(b, 1.)).color_space(gpui::ColorSpace::Oklab))
                .text_color(gpui::white())
                .child(div().absolute().right(w * -0.12).bottom(w * -0.1).opacity(0.2).child(icon(
                    st.glyph.icon(),
                    f32::from(w) * 0.7,
                    gpui::white(),
                )))
                .child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .top(px(11.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .opacity(0.9)
                        .child(icon("infinity", 14., gpui::white()))
                        .child("STATION"),
                )
                .when(is_cur, |d| {
                    d.child(div().absolute().right(px(12.)).top(px(10.)).child(crate::ui::kit::playing_bars(
                        format!("station-{}", st.id),
                        15.,
                        gpui::white(),
                        playing,
                    )))
                })
                .child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .right(px(12.))
                        .bottom(px(11.))
                        .text_size(px(((f32::from(w) * 0.24).round() / 2.).clamp(16., 22.)))
                        .line_height(px((f32::from(w) * 0.13).clamp(18., 24.)))
                        .font_weight(gpui::FontWeight::EXTRA_BOLD)
                        .child(name),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(9.))
                        .bottom(px(9.))
                        .size(px(42.))
                        .rounded_full()
                        .bg(t.primary_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .shadow_lg()
                        .when(!(is_cur || loading), |d| d.invisible().group_hover("card", |s| s.visible()))
                        .child(crate::ui::kit::swap_icon(
                            &format!("station-fab-{}", st.id),
                            if loading {
                                "refresh"
                            } else if is_cur && playing {
                                "pause"
                            } else {
                                "play"
                            },
                            17.,
                            t.primary_fg,
                        )),
                ),
        )
        .child(div().mt(px(9.)).text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).truncate().child(st.title.clone()))
        .child(div().text_size(px(13.5)).text_color(t.text_2).truncate().child(st.subtitle.clone()))
        .into_any_element()
}

/// One row of the Quick picks grid.
pub fn quick_pick(songs: &[Song], i: usize, w: Pixels, cx: &App) -> AnyElement {
    let t = theme(cx);
    let s = &songs[i];
    let list = songs.to_vec();
    let menu_song = s.clone();
    let hover = t.hover;
    div()
        .id(("qp", i))
        .w(w)
        .flex_none()
        .h(px(58.))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(8.))
        .rounded(px(11.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(gpui::MouseButton::Right, move |ev, _, cx| {
            let items = crate::ui::menu::song_items(&menu_song, cx);
            state::open_menu(ev.position, items, cx);
        })
        .on_click(move |_, _, cx| {
            let l = list.clone();
            state::player(cx).update(cx, |p, cx| p.play_songs(l, i, Some("Quick picks".into()), false, cx));
        })
        .child(div().size(px(46.)).flex_none().child(cover(s.cover_art.as_deref(), 100, 5., cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(crate::ui::kit::title_link(
                    format!("qp-ti-{}", s.id),
                    s.album_id.as_deref(),
                    div().text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).truncate().child(s.title.clone()),
                ))
                .child(crate::ui::kit::artist_links(&format!("qp-ar-{}", s.id), s, 13., t.text_2)),
        )
        .child(div().text_size(px(13.)).text_color(t.text_3).child(fmt_time(s.dur())))
        .into_any_element()
}

/// A colour for a genre name (stable hue from a hash).
pub fn genre_colour(name: &str, dark: bool) -> Hsla {
    let h = name.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    crate::color::oklch(if dark { 0.46 } else { 0.72 }, 0.1, (h % 360) as f32)
}
