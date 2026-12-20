//! Home: continue-listening banner, quick picks, mixes, stations and a long
//! list of personalised rows. Rows below the fold only load when you scroll
//! near them; the page itself is kept alive by the shell so coming back is
//! instant (and keeps your scroll position).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, BoxShadow, Context, ElementId, IntoElement, ParentElement, Pixels, Render, Styled, Window, canvas, div,
    linear_color_stop, linear_gradient, point, prelude::*, px,
};

use crate::api::{Album, Artist, Genre, Playlist, Song};
use crate::home_data::{self, Decade, Spotlight};
use crate::palette::{self, Palette};
use crate::player::PlayerEvent;
use crate::recommend::{self, Mix};
use crate::state::{self, Loadable, Route, fetch, load_into};
use crate::stations::{self, Station};
use crate::theme::{Theme, theme};
use crate::ui::home_widgets::{genre_colour, mix_card, quick_pick, station_card};
use crate::ui::kit::{
    SmoothScroll, album_card, artist_card, card_row, card_width, cover, cover_corners, icon, icon_btn, pill, playlist_card, section_head,
};
use crate::ui::pages::{Sticky, content_width, pad, page_scroll};

/// Sections that load lazily, in page order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lazy {
    MostPlayed,
    Playlists,
    BecausePlayed,
    TopArtists,
    Spotlight,
    Discover,
    BecauseListen,
    NewFromFavourites,
    GenreRows,
    Decades,
    Rediscover,
    Starred,
    Highest,
    GenreMixes,
    Random,
}

const LAZY: [Lazy; 15] = [
    Lazy::MostPlayed,
    Lazy::Playlists,
    Lazy::BecausePlayed,
    Lazy::TopArtists,
    Lazy::Spotlight,
    Lazy::Discover,
    Lazy::BecauseListen,
    Lazy::NewFromFavourites,
    Lazy::GenreRows,
    Lazy::Decades,
    Lazy::Rediscover,
    Lazy::Starred,
    Lazy::Highest,
    Lazy::GenreMixes,
    Lazy::Random,
];

pub struct HomePage {
    scroll: SmoothScroll,
    quick: Loadable<Vec<Song>>,
    mixes: Loadable<Vec<Mix>>,
    stations: Loadable<Vec<Station>>,
    recent: Loadable<Vec<Album>>,
    newest: Loadable<Vec<Album>>,
    frequent: Loadable<Vec<Album>>,
    playlists: Loadable<Vec<Playlist>>,
    because_played: Loadable<Option<(Album, Vec<Album>)>>,
    top_artists: Loadable<Vec<Artist>>,
    spotlight: Loadable<Option<Spotlight>>,
    discover: Loadable<Vec<Album>>,
    because_listen: Loadable<Option<(String, Vec<Artist>)>>,
    new_fav: Loadable<Vec<Album>>,
    genre_rows: Loadable<Vec<(String, Vec<Album>)>>,
    decades: Loadable<Vec<Decade>>,
    rediscover: Loadable<Vec<Album>>,
    starred: Loadable<Vec<Album>>,
    highest: Loadable<Vec<Album>>,
    genres: Loadable<Vec<Genre>>,
    random: Loadable<Vec<Album>>,
    requested: Vec<Lazy>,
    tops: Rc<RefCell<Vec<f32>>>,
    hero_palette: Option<Palette>,
    palette_for: Option<String>,
}

impl HomePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        let mut p = Self {
            scroll: SmoothScroll::new(),
            quick: Loadable::Loading,
            mixes: Loadable::Loading,
            stations: Loadable::Loading,
            recent: Loadable::Loading,
            newest: Loadable::Loading,
            frequent: Loadable::Loading,
            playlists: Loadable::Loading,
            because_played: Loadable::Loading,
            top_artists: Loadable::Loading,
            spotlight: Loadable::Loading,
            discover: Loadable::Loading,
            because_listen: Loadable::Loading,
            new_fav: Loadable::Loading,
            genre_rows: Loadable::Loading,
            decades: Loadable::Loading,
            rediscover: Loadable::Loading,
            starred: Loadable::Loading,
            highest: Loadable::Loading,
            genres: Loadable::Loading,
            random: Loadable::Loading,
            requested: Vec::new(),
            tops: Rc::new(RefCell::new(vec![f32::MAX; LAZY.len()])),
            hero_palette: None,
            palette_for: None,
        };
        #[cfg(debug_assertions)]
        if let Some(y) = std::env::var("RESONANCE_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
            // development aid: scroll down in steps (so lazy sections load) to `y`
            cx.spawn(async move |this, cx| {
                for k in 1..=10 {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.scroll.jump_to(y * k as f32 / 10.);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        p.load_quick(cx);
        p.load_mixes(false, cx);
        load_into(cx, |c| Ok(stations::list(c)), |v: &mut Self| &mut v.stations);
        load_into(cx, |c| c.album_list("recent", 18, 0), |v: &mut Self| &mut v.recent);
        load_into(cx, |c| c.album_list("newest", 18, 0), |v: &mut Self| &mut v.newest);
        p
    }

    fn load_quick(&mut self, cx: &mut Context<Self>) {
        let current = state::player(cx).read(cx).current().cloned();
        load_into(cx, move |c| Ok(home_data::quick_picks(c, current, 20)), |v: &mut Self| &mut v.quick);
    }

    fn load_mixes(&mut self, force: bool, cx: &mut Context<Self>) {
        if force {
            self.mixes = Loadable::Loading;
        }
        load_into(cx, move |c| Ok(recommend::mixes(c, force)), |v: &mut Self| &mut v.mixes);
    }

    fn request(&mut self, s: Lazy, cx: &mut Context<Self>) {
        if self.requested.contains(&s) {
            return;
        }
        self.requested.push(s);
        match s {
            Lazy::MostPlayed => load_into(cx, |c| c.album_list("frequent", 18, 0), |v: &mut Self| &mut v.frequent),
            Lazy::Playlists => load_into(cx, |c| c.playlists(), |v: &mut Self| &mut v.playlists),
            Lazy::BecausePlayed => load_into(cx, |c| Ok(home_data::because_you_played(c)), |v: &mut Self| &mut v.because_played),
            Lazy::TopArtists => load_into(cx, |c| Ok(home_data::top_artists(c, 12)), |v: &mut Self| &mut v.top_artists),
            Lazy::Spotlight => load_into(cx, |c| Ok(home_data::artist_spotlight(c)), |v: &mut Self| &mut v.spotlight),
            Lazy::Discover => load_into(cx, |c| Ok(home_data::discover(c)), |v: &mut Self| &mut v.discover),
            Lazy::BecauseListen => load_into(cx, |c| Ok(home_data::because_you_listen(c)), |v: &mut Self| &mut v.because_listen),
            Lazy::NewFromFavourites => load_into(cx, |c| Ok(home_data::new_from_favourites(c)), |v: &mut Self| &mut v.new_fav),
            Lazy::GenreRows => load_into(cx, |c| Ok(home_data::genre_spotlights(c, 2)), |v: &mut Self| &mut v.genre_rows),
            Lazy::Decades => load_into(cx, |c| Ok(home_data::decades(c)), |v: &mut Self| &mut v.decades),
            Lazy::Rediscover => load_into(cx, |c| Ok(home_data::rediscover(c)), |v: &mut Self| &mut v.rediscover),
            Lazy::Starred => load_into(cx, |c| c.starred().map(|r| r.album.into_iter().take(18).collect()), |v: &mut Self| &mut v.starred),
            Lazy::Highest => load_into(cx, |c| c.album_list("highest", 18, 0), |v: &mut Self| &mut v.highest),
            Lazy::GenreMixes => load_into(cx, |c| c.genres(), |v: &mut Self| &mut v.genres),
            Lazy::Random => load_into(cx, |c| c.album_list("random", 18, 0), |v: &mut Self| &mut v.random),
        }
    }

    fn load_palette(&mut self, art: Option<String>, cx: &mut Context<Self>) {
        let Some(art) = art else { return };
        if self.palette_for.as_ref() == Some(&art) {
            return;
        }
        self.palette_for = Some(art.clone());
        fetch(
            cx,
            move |c| palette::from_image_bytes(&c.bytes(&c.cover_url(&art, 96))?).ok_or_else(|| anyhow::anyhow!("undecodable cover")),
            |this: &mut Self, res, _| this.hero_palette = res.ok(),
        );
    }

    // ---- sections ------------------------------------------------------------

    fn hero(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let player = state::player(cx);
        let (song, playing, left, hero_badge) = {
            let p = player.read(cx);
            let badge = p.current().filter(|_| p.radio.is_none()).map(|s| crate::ui::quality::song_badge(s, p.stream.as_ref()));
            // while radio plays, the banner offers the queue/recent album instead
            (p.current().cloned().filter(|_| p.radio.is_none()), p.playing && p.radio.is_none(), (p.duration - p.live_position()).max(0.), badge)
        };
        let fallback = self.recent.ready().and_then(|r| r.first().cloned());
        if song.is_none() && fallback.is_none() {
            return None;
        }
        let cover_id = song.as_ref().and_then(|s| s.cover_art.clone()).or_else(|| fallback.as_ref().and_then(|a| a.cover_art.clone()));
        self.load_palette(cover_id.clone(), cx);
        let album_name = song.as_ref().and_then(|s| s.album.clone()).or_else(|| fallback.as_ref().map(|a| a.name.clone())).unwrap_or_default();
        let album_id = song.as_ref().and_then(|s| s.album_id.clone()).or_else(|| fallback.as_ref().map(|a| a.id.clone()));
        // Sized from the content width: tiny / narrow windows shrink the cover and title so the
        // text gets the room (the buttons tuck under the cover); wide ones grow the cover and
        // title and move the buttons to the right instead of leaving a long empty strip.
        let cw = crate::ui::pages::main_width() - 2. - pad() * 2.;
        let wide = cw >= 1100.;
        let big = cw >= 1600.;
        let (cover_px, title_px, artist_px, padding, gap) = if cw < 420. {
            (76., 20., 15., 12., 12.)
        } else if cw < 620. {
            (96., 22., 16., 14., 14.)
        } else if !wide {
            (150., 30., 17., 16., 26.)
        } else if !big {
            ((cw * 0.12).clamp(170., 200.).round(), 34., 18., 20., 30.)
        } else {
            ((cw * 0.11).clamp(190., 230.).round(), 40., 19., 24., 36.)
        };
        let narrow = cw < 620.;
        // concentric corners: banner radius = cover radius + padding
        let cover_r = if wide { 12. } else { 10. };
        let artist = match (&song, &fallback) {
            (Some(s), _) => crate::ui::kit::artist_links("hero-banner-artist", s, artist_px, t.text),
            (None, Some(a)) => crate::ui::kit::album_artist_links("hero-banner-artist", a, artist_px, t.text),
            _ => div().into_any_element(),
        };
        let kicker = match (&song, playing) {
            (Some(_), true) => "Now playing",
            (Some(_), false) => "Continue listening",
            _ => "Jump back in",
        };
        let status = match &song {
            Some(s) => {
                format!("{}{} · {} left", s.title, s.track.map(|n| format!(" · track {n}")).unwrap_or_default(), crate::ui::kit::fmt_time(left))
            }
            None => fallback.as_ref().map(|a| a.song_count.map(|n| format!("{n} songs")).unwrap_or_default()).unwrap_or_default(),
        };
        // the cover colour pulled towards the panel, mixed in OKLCH
        let tint = |c: gpui::Hsla, f: f32| -> gpui::Hsla {
            let k = crate::color::lch(c);
            crate::color::mix(t.panel, k.with_c(k.c * (1. - f * 0.4)).into(), 1. - f)
        };
        let bg = match self.hero_palette {
            Some(pal) => linear_gradient(100., linear_color_stop(tint(pal.base, 0.6), 0.), linear_color_stop(tint(pal.accent, 0.55), 0.7))
                .color_space(gpui::ColorSpace::Oklab),
            None => linear_gradient(100., linear_color_stop(t.panel_2, 0.), linear_color_stop(t.panel_2, 1.)).color_space(gpui::ColorSpace::Oklab),
        };
        let open_album = album_id.clone();
        let has_song = song.is_some();
        let fb = fallback.clone();
        let shuffle_album = album_id.clone();
        let shuffle_name = album_name.clone();
        let mut buttons = Some(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(10.))
                                .when(!wide, |d| d.mt(px(10.)))
                                .when(wide, |d| d.flex_none().self_center())
                                .when(narrow, |d| d.ml(px(-(cover_px + gap))))
                                .child(pill(
                                    "hero-play",
                                    Some(if has_song && playing { "pause" } else { "play" }),
                                    if has_song && playing {
                                        "Pause"
                                    } else if has_song {
                                        "Resume"
                                    } else {
                                        "Play"
                                    },
                                    true,
                                    &t,
                                    move |_, _, cx| {
                                        if has_song {
                                            state::player(cx).update(cx, |p, cx| p.toggle(cx));
                                        } else if let Some(a) = &fb {
                                            let id = a.id.clone();
                                            state::spawn_app(
                                                cx,
                                                move |c| c.album(&id),
                                                |a, cx| {
                                                    let n = a.name.clone();
                                                    state::player(cx).update(cx, |p, cx| p.play_songs(a.song, 0, Some(n), false, cx));
                                                },
                                            );
                                        }
                                    },
                                ))
                                .child(pill("hero-shuffle", Some("shuffle"), "Shuffle", false, &t, move |_, _, cx| {
                                    let Some(id) = shuffle_album.clone() else { return };
                                    let name = shuffle_name.clone();
                                    state::spawn_app(
                                        cx,
                                        move |c| c.album(&id),
                                        move |a, cx| {
                                            state::player(cx).update(cx, |p, cx| p.play_songs(a.song, 0, Some(name), true, cx));
                                        },
                                    );
                                })),
        );
        Some(
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(gap))
                .p(px(padding))
                .mb(px(34.))
                .rounded(px(cover_r + padding))
                .bg(bg)
                .child(
                    div()
                        .id("hero-cover")
                        .size(px(cover_px))
                        .self_start()
                        .flex_none()
                        .cursor_pointer()
                        .shadow(vec![BoxShadow {
                            color: gpui::black().opacity(0.35),
                            offset: point(px(0.), px(12.)),
                            blur_radius: px(30.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .rounded(px(cover_r))
                        .on_click(move |_, _, cx| {
                            if let Some(a) = &open_album {
                                state::navigate(Route::Album(a.clone()), cx)
                            }
                        })
                        .child(cover(cover_id.as_deref(), if cover_px > 180. { 500 } else { 400 }, cover_r, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(13.)).text_color(t.text_2).font_weight(gpui::FontWeight::MEDIUM).child(kicker))
                        .child(
                            div()
                                .text_size(px(title_px))
                                .font_weight(gpui::FontWeight::EXTRA_BOLD)
                                .truncate()
                                .child(album_name),
                        )
                        .child(div().flex().child(artist))
                        .child(div().text_size(px(13.5)).text_color(t.text_2).truncate().child(status))
                        .when_some(hero_badge, |d, b| {
                            d.child(div().ml(px(-7.)).flex().child(crate::ui::quality::badge("hero-quality", Some(b), true, cx)))
                        })
                        .when(!wide, |d| d.child(buttons.take().unwrap()))
                )
                .when(wide, |d| d.child(buttons.take().unwrap()))
                .into_any_element(),
        )
    }

    fn quick_picks(&self, cw: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let refresh = icon_btn(
            "qp-refresh",
            "refresh",
            17.,
            t.text_2,
            &t,
            cx.listener(|this, _, _, cx| {
                this.quick = Loadable::Loading;
                this.load_quick(cx);
                cx.notify();
            }),
        )
        .into_any_element();
        // as many 300px+ columns as fit; a single column leaves a peek of the next
        let cwf = f32::from(cw);
        let cols = ((cwf + 18.) / 318.).floor().clamp(1., 5.);
        let col_w = if cols <= 1. { px(cwf - 36.) } else { px((cwf - 18. * (cols - 1.)) / cols) };
        let body = match &self.quick {
            Loadable::Ready(list) if list.is_empty() => return None,
            Loadable::Failed(_) => return None,
            Loadable::Loading => div().h(px(4. * 58.)).into_any_element(),
            Loadable::Ready(list) => {
                let cols = list.len().div_ceil(4);
                div()
                    .id("qp-grid")
                    .flex()
                    .gap(px(18.))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .children(
                        (0..cols)
                            .map(|c| div().flex().flex_col().children((c * 4..(c * 4 + 4).min(list.len())).map(|i| quick_pick(list, i, col_w, cx)))),
                    )
                    .into_any_element()
            }
        };
        Some(section(&t, "Quick picks", Some(refresh), body))
    }

    fn mixes_row(&self, special: bool, w: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let title = if special { "Your mixes" } else { "Made for you" };
        let right = (!special).then(|| {
            icon_btn(
                "mix-refresh",
                "refresh",
                17.,
                t.text_2,
                &t,
                cx.listener(|this, _, _, cx| {
                    this.load_mixes(true, cx);
                    cx.notify();
                }),
            )
            .into_any_element()
        });
        let cards: Vec<AnyElement> = match &self.mixes {
            Loadable::Loading if !special => skeletons(4, w, &t),
            Loadable::Ready(list) => list.iter().filter(|m| m.special == special).map(|m| mix_card(m, w, cx)).collect(),
            _ => return None,
        };
        if cards.is_empty() {
            return None;
        }
        Some(section(&t, title, right, card_row(("mix-row", special as usize), cards).into_any_element()))
    }

    fn stations_row(&self, w: Pixels, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let cards: Vec<AnyElement> = match &self.stations {
            Loadable::Loading => skeletons(6, w, &t),
            Loadable::Ready(list) if !list.is_empty() => list.iter().map(|s| station_card(s, w, cx)).collect(),
            _ => return None,
        };
        Some(section(&t, "Stations", None, card_row("stations", cards).into_any_element()))
    }

    fn spotlight(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let Loadable::Ready(Some(sp)) = &self.spotlight else { return None };
        let art = sp.artist.cover_art.clone().unwrap_or_else(|| sp.artist.id.clone());
        let bio = sp.info.biography.as_deref().map(strip_html).unwrap_or_default();
        let top = sp.top.clone();
        let source = format!("{} top songs", sp.artist.name);
        let artist_id = sp.artist.id.clone();
        let rows = sp.top.iter().enumerate().map(|(i, s)| {
            let list = top.clone();
            let src = source.clone();
            let hover = t.hover;
            div()
                .id(("sp-row", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(50.))
                .px(px(8.))
                .rounded(px(11.))
                .cursor_pointer()
                .hover(move |st| st.bg(hover))
                .on_click(move |_, _, cx| {
                    let (l, src) = (list.clone(), src.clone());
                    state::player(cx).update(cx, |p, cx| p.play_songs(l, i, Some(src), false, cx));
                })
                .child(div().w(px(18.)).text_color(t.text_3).text_size(px(13.)).child((i + 1).to_string()))
                .child(div().size(px(38.)).flex_none().child(cover(s.cover_art.as_deref(), 80, 5., cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(crate::ui::kit::title_link(
                            format!("sp-ti-{i}"),
                            s.album_id.as_deref(),
                            div().text_size(px(14.)).font_weight(gpui::FontWeight::MEDIUM).truncate().child(s.title.clone()),
                        ))
                        .child(div().text_size(px(12.5)).text_color(t.text_2).truncate().child(s.album.clone().unwrap_or_default())),
                )
        });
        let play_top = top.clone();
        let play_src = source.clone();

        // Sized from the width the page gives it: stacked in narrow windows, photo + text
        // over the songs in medium ones, three columns from ~1000 px, growing on ultrawides.
        let cw = crate::ui::pages::main_width() - 2. - pad() * 2.;
        let tier = if cw < 600. {
            0
        } else if cw < 980. {
            1
        } else {
            2
        };
        let (art_px, name_px, bio_lines, padding, gap) = match tier {
            0 => (if cw < 420. { 76. } else { 96. }, if cw < 420. { 22. } else { 26. }, 3, 16., 14.),
            1 => (140., 28., 3, 20., 22.),
            _ => {
                let big = cw >= 1600.;
                ((cw * 0.12).clamp(170., 240.).round(), if big { 38. } else { 32. }, if big { 4 } else { 3 }, if big { 32. } else { 24. }, if big { 40. } else { 30. })
            }
        };
        let art = div()
            .id("sp-art")
            .size(px(art_px))
            .flex_none()
            .cursor_pointer()
            .on_click(move |_, _, cx| state::navigate(Route::Artist(artist_id.clone()), cx))
            .child(cover(Some(&art), if art_px > 180. { 500 } else { 400 }, 999., cx));
        let label = div().text_size(px(13.)).text_color(t.text_2).font_weight(gpui::FontWeight::MEDIUM).child("Artist spotlight");
        let name = div().text_size(px(name_px)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(sp.artist.name.clone());
        let bio_el = (!bio.is_empty())
            .then(|| div().text_size(px(14.)).line_height(px(21.)).text_color(t.text_2).line_clamp(bio_lines).child(bio.clone()));
        let play = div().flex().child(pill("sp-play", Some("play"), "Play top songs", true, &t, move |_, _, cx| {
            let (l, s) = (play_top.clone(), play_src.clone());
            state::player(cx).update(cx, |p, cx| p.play_songs(l, 0, Some(s), false, cx));
        }));
        let songs = (!sp.top.is_empty()).then(|| div().flex().flex_col().children(rows));
        let shell = div().mb(px(34.)).p(px(padding)).rounded(px(18.)).bg(t.panel_2).flex().gap(px(gap));
        let el = match tier {
            // narrow: small photo beside the name, then bio, play and the songs full width
            0 => shell
                .flex_col()
                .child(div().flex().items_center().gap(px(14.)).child(art).child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(label).child(name)))
                .children(bio_el)
                .child(play)
                .children(songs),
            // medium: photo + text on top, songs below
            1 => shell
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(24.))
                        .child(art)
                        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(label).child(name).children(bio_el).child(play.mt(px(6.)))),
                )
                .children(songs),
            // wide: photo | text | songs, the song column growing with the width
            _ => {
                let songs_w = (cw * 0.3).clamp(340., 520.).round();
                shell
                    .items_center()
                    .child(art)
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(label).child(name).children(bio_el).child(play.mt(px(8.))))
                    .children(songs.map(|s| s.w(px(songs_w)).flex_none()))
            }
        };
        Some(el.into_any_element())
    }

    fn decades_row(&self, w: Pixels, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let Loadable::Ready(list) = &self.decades else { return None };
        if list.is_empty() {
            return None;
        }
        let tiles: Vec<AnyElement> = list
            .iter()
            .map(|d| {
                let dec = d.clone();
                let half = w / 2.;
                let mosaic = if d.covers.len() >= 4 {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .child(div().size(half).child(cover_corners(Some(&d.covers[0]), 160, 0, 10., cx)))
                                .child(div().size(half).child(cover_corners(Some(&d.covers[1]), 160, 1, 10., cx))),
                        )
                        .child(
                            div()
                                .flex()
                                .child(div().size(half).child(cover_corners(Some(&d.covers[2]), 160, 2, 10., cx)))
                                .child(div().size(half).child(cover_corners(Some(&d.covers[3]), 160, 3, 10., cx))),
                        )
                        .into_any_element()
                } else {
                    div().size(w).child(cover(d.covers.first().map(String::as_str), 300, 10., cx)).into_any_element()
                };
                div()
                    .id(ElementId::Name(format!("decade-{}", d.label).into()))
                    .group("card")
                    .relative()
                    .size(w)
                    .flex_none()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let d = dec.clone();
                        let label = format!("{} mix", d.label);
                        state::spawn_app_any(
                            cx,
                            move |c| home_data::decade_songs(c, &d),
                            move |songs, cx| {
                                state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(label), false, cx));
                            },
                        );
                    })
                    .child(mosaic)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(10.))
                            .bg(linear_gradient(
                                180.,
                                linear_color_stop(gpui::black().opacity(0.05), 0.),
                                linear_color_stop(gpui::black().opacity(0.6), 1.),
                            )
                            .color_space(gpui::ColorSpace::Oklab))
                            .flex()
                            .items_end()
                            .p(px(14.))
                            .child(
                                div().text_color(gpui::white()).text_size(px(30.)).font_weight(gpui::FontWeight::EXTRA_BOLD).child(d.label.clone()),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        Some(section(&t, "Through the decades", None, card_row("decades", tiles).into_any_element()))
    }

    fn genre_mixes(&self, cw: Pixels, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let Loadable::Ready(genres) = &self.genres else { return None };
        let mut top = genres.clone();
        top.sort_by(|a, b| b.song_count.cmp(&a.song_count));
        top.truncate(6);
        if top.is_empty() {
            return None;
        }
        let cols = if f32::from(cw) > 900. { 3 } else { 2 };
        let w = px(((f32::from(cw) - 14. * (cols as f32 - 1.)) / cols as f32).floor() - 1.);
        let tiles = top.into_iter().enumerate().map(|(i, g)| {
            let name = g.value.clone();
            div()
                .id(("genre-mix", i))
                .w(w)
                .h(px(92.))
                .p(px(16.))
                .rounded(px(12.))
                .bg(genre_colour(&g.value, t.dark))
                .text_color(gpui::white())
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .on_click(move |_, _, cx| {
                    let n = name.clone();
                    state::spawn_app(
                        cx,
                        move |c| c.random_songs_by(60, Some(&n), None).map(|s| (s, n)),
                        |(songs, n), cx| {
                            state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(format!("{n} mix")), false, cx));
                        },
                    );
                })
                .child(div().text_size(px(19.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(g.value.clone()))
                .child(div().text_size(px(13.)).opacity(0.85).child(format!("{} songs · play mix", g.song_count)))
        });
        Some(section(&t, "Genre mixes", None, div().flex().flex_wrap().gap(px(14.)).children(tiles).into_any_element()))
    }
}

fn section(t: &Theme, title: &str, right: Option<AnyElement>, body: AnyElement) -> AnyElement {
    div().mb(px(34.)).child(section_head(title, t, right)).child(body).into_any_element()
}

fn skeletons(n: usize, w: Pixels, t: &Theme) -> Vec<AnyElement> {
    (0..n).map(|_| div().w(w).h(w).flex_none().rounded(px(8.)).bg(t.panel_2).into_any_element()).collect()
}

fn albums_section(t: &Theme, id: &str, title: &str, data: &Loadable<Vec<Album>>, w: Pixels, cx: &App) -> Option<AnyElement> {
    let cards: Vec<AnyElement> = match data {
        Loadable::Loading => skeletons(6, w, t),
        Loadable::Ready(list) if !list.is_empty() => list.iter().map(|a| album_card(a, w, cx)).collect(),
        _ => return None,
    };
    Some(section(t, title, None, card_row(ElementId::Name(id.to_string().into()), cards).into_any_element()))
}

fn artists_section(t: &Theme, id: &str, title: &str, list: &[Artist], w: Pixels, cx: &App) -> Option<AnyElement> {
    if list.is_empty() {
        return None;
    }
    let cards = list.iter().map(|a| artist_card(a, w, cx)).collect();
    Some(section(t, title, None, card_row(ElementId::Name(id.to_string().into()), cards).into_any_element()))
}

/// Last.fm bios come as HTML with a "Read more" link.
fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for ch in s.chars() {
        match ch {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").split("Read more on Last.fm").next().unwrap_or("").trim().to_string()
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let cw = content_width(window, cx);
        let (_, w) = card_width(cw, 168.);

        // load lazy sections once they come within ~a screen of the viewport
        let view_bottom = -f32::from(self.scroll.handle.offset().y) + f32::from(self.scroll.handle.bounds().size.height).max(800.);
        let due: Vec<Lazy> = {
            let tops = self.tops.borrow();
            LAZY.iter().enumerate().filter(|(i, s)| tops[*i] < view_bottom + 900. && !self.requested.contains(s)).map(|(_, s)| *s).collect()
        };
        for s in due {
            self.request(s, cx);
        }

        let mut eager: Vec<AnyElement> = Vec::new();
        eager.extend(self.hero(cx));
        eager.extend(self.quick_picks(cw, cx));
        eager.extend(self.mixes_row(false, w, cx));
        eager.extend(self.stations_row(w, cx));
        eager.extend(albums_section(&t, "home-recent", "Recently played", &self.recent, w, cx));
        eager.extend(albums_section(&t, "home-newest", "Recently added", &self.newest, w, cx));
        eager.extend(self.mixes_row(true, w, cx));

        // lazy slots: a measured wrapper per section (a placeholder until requested)
        let mut lazy: Vec<AnyElement> = Vec::new();
        for (i, s) in LAZY.iter().enumerate() {
            let content: Option<AnyElement> = if !self.requested.contains(s) {
                Some(div().h(px(280.)).into_any_element())
            } else {
                match s {
                    Lazy::MostPlayed => albums_section(&t, "home-frequent", "Most played", &self.frequent, w, cx),
                    Lazy::Playlists => match &self.playlists {
                        Loadable::Ready(p) if !p.is_empty() => Some(section(
                            &t,
                            "Your playlists",
                            None,
                            card_row("home-pl", p.iter().map(|p| playlist_card(p, w, cx)).collect()).into_any_element(),
                        )),
                        _ => None,
                    },
                    Lazy::BecausePlayed => match &self.because_played {
                        Loadable::Ready(Some((seed, albums))) => {
                            albums_section(&t, "home-because", &format!("Because you played {}", seed.name), &Loadable::Ready(albums.clone()), w, cx)
                        }
                        _ => None,
                    },
                    Lazy::TopArtists => self.top_artists.ready().and_then(|a| artists_section(&t, "home-top-artists", "Your top artists", a, w, cx)),
                    Lazy::Spotlight => self.spotlight(cx),
                    Lazy::Discover => albums_section(&t, "home-discover", "Discover: albums you haven't played", &self.discover, w, cx),
                    Lazy::BecauseListen => match &self.because_listen {
                        Loadable::Ready(Some((name, artists))) => {
                            artists_section(&t, "home-listen", &format!("Because you listen to {name}"), artists, w, cx)
                        }
                        _ => None,
                    },
                    Lazy::NewFromFavourites => match &self.new_fav {
                        Loadable::Ready(a) if a.len() >= 2 => albums_section(&t, "home-newfav", "New from artists you love", &self.new_fav, w, cx),
                        _ => None,
                    },
                    Lazy::GenreRows => self.genre_rows.ready().map(|rows| {
                        div()
                            .children(rows.iter().enumerate().filter_map(|(k, (g, albums))| {
                                albums_section(&t, &format!("home-genre-{k}"), &format!("{g} for you"), &Loadable::Ready(albums.clone()), w, cx)
                            }))
                            .into_any_element()
                    }),
                    Lazy::Decades => self.decades_row(w, cx),
                    Lazy::Rediscover => match &self.rediscover {
                        Loadable::Ready(a) if !a.is_empty() => albums_section(&t, "home-rediscover", "Rediscover", &self.rediscover, w, cx),
                        _ => None,
                    },
                    Lazy::Starred => match &self.starred {
                        Loadable::Ready(a) if !a.is_empty() => albums_section(&t, "home-starred", "From your favourites", &self.starred, w, cx),
                        _ => None,
                    },
                    Lazy::Highest => match &self.highest {
                        Loadable::Ready(a) if !a.is_empty() => albums_section(&t, "home-highest", "Your highest rated", &self.highest, w, cx),
                        _ => None,
                    },
                    Lazy::GenreMixes => self.genre_mixes(cw, cx),
                    Lazy::Random => match &self.random {
                        Loadable::Ready(a) if !a.is_empty() => {
                            let right = icon_btn(
                                "random-refresh",
                                "shuffle",
                                17.,
                                t.text_2,
                                &t,
                                cx.listener(|this, _, _, cx| {
                                    this.random = Loadable::Loading;
                                    load_into(cx, |c| c.album_list("random", 18, 0), |v: &mut Self| &mut v.random);
                                    cx.notify();
                                }),
                            )
                            .into_any_element();
                            let cards = a.iter().map(|al| album_card(al, w, cx)).collect();
                            Some(section(&t, "Random picks", Some(right), card_row("home-random", cards).into_any_element()))
                        }
                        _ => None,
                    },
                }
            };
            let tops = self.tops.clone();
            let handle = self.scroll.handle.clone();
            let measure = canvas(
                move |b: Bounds<Pixels>, _, _| {
                    let c = handle.bounds();
                    tops.borrow_mut()[i] = f32::from(b.origin.y) - f32::from(c.origin.y) - f32::from(handle.offset().y);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size(px(1.));
            lazy.push(div().relative().child(measure).children(content).into_any_element());
        }

        let _ = icon;
        let sticky = Sticky::titled("Home");
        page_scroll(sticky, "home-scroll", &self.scroll, div().px(px(pad())).pt(px(10.)).pb(px(40.)).children(eager).children(lazy), cx)
    }
}
