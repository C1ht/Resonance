//! The pages shown in the main panel, plus their shared pieces.

pub mod album;
pub mod albums;
pub mod artist;
pub mod artists;
pub mod downloaded;
pub mod favourites;
pub mod folders;
pub mod genres;
pub mod home;
pub mod mix;
pub mod playlist;
pub mod playlists;
pub mod radio;
pub mod search;
pub mod settings;
pub mod songs;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, Bounds, IntoElement, ParentElement, Pixels, Styled, Window, canvas, div, prelude::*, px};

use crate::api::Song;
use crate::state;
use crate::theme::Theme;
use crate::ui::kit::{SmoothScroll, pill};

/// Widest page content gets; wider main panels centre it (an ultrawide
/// window shouldn't stretch track rows across the whole screen).
pub const MAX_CONTENT: f32 = 2100.;

thread_local! {
    /// Width of the main panel this frame (set by the shell before pages render).
    static MAIN_W: std::cell::Cell<f32> = const { std::cell::Cell::new(1200.) };
}

/// Called by the shell each frame with the main panel's width.
pub fn set_main_width(w: f32) {
    MAIN_W.with(|c| c.set(w));
}

pub fn main_width() -> f32 {
    MAIN_W.with(|c| c.get())
}

/// Horizontal page padding: tighter in small windows, roomier in big ones,
/// and growing past `MAX_CONTENT` so content stays centred.
pub fn pad() -> f32 {
    let w = main_width();
    let base: f32 = if w < 520. {
        16.
    } else if w < 900. {
        24.
    } else if w < 2000. {
        32.
    } else {
        44.
    };
    base.max((w - MAX_CONTENT) / 2.)
}

/// Width available to page content (the main panel minus its padding).
pub fn content_width(_window: &Window, _cx: &App) -> Pixels {
    px((main_width() - 2. - pad() * 2.).max(260.))
}

/// Height of the shell's floating top bar (back/forward); page content starts
/// below it and scrolls underneath.
pub const TOP_BAR: f32 = 52.;

/// What a page's sticky header shows once its own heading has scrolled away.
pub struct Sticky {
    pub title: String,
    /// scroll offset at which the title fades in (where the page heading goes under the bar)
    pub reveal_at: f32,
    pub play: Option<(Arc<Vec<Song>>, String)>,
    /// cover colour washed down from the top of the page (and into the bar)
    pub tint: Option<gpui::Hsla>,
}

impl Sticky {
    /// A page with a plain `page_title` heading.
    pub fn titled(title: impl Into<String>) -> Self {
        Self { title: title.into(), reveal_at: 46., play: None, tint: None }
    }

    /// A page with a big hero header.
    pub fn hero(title: impl Into<String>) -> Self {
        Self { title: title.into(), reveal_at: 210., play: None, tint: None }
    }

    /// Tints the page top with `cover`'s colour (loads it in the background).
    pub fn with_cover(mut self, cover: Option<&str>, view: gpui::EntityId, cx: &mut App) -> Self {
        let dark = crate::theme::theme(cx).dark;
        self.tint = cover.and_then(|c| crate::palette::cached(c, view, cx)).map(|p| crate::palette::header_tint(&p, dark));
        self
    }

    pub fn with_play(mut self, songs: Arc<Vec<Song>>, source: String) -> Self {
        if !songs.is_empty() {
            self.play = Some((songs, source));
        }
        self
    }
}

/// A page's scroll area: content starts under the floating top bar and slides
/// beneath it. The bar fills in as you scroll, and once the page heading is
/// gone it shows the title (and a play button) so you always know where you are.
pub fn page_scroll(sticky: Sticky, id: &'static str, scroll: &SmoothScroll, content: impl IntoElement, cx: &App) -> AnyElement {
    let t = crate::theme::theme(cx);
    let off = -f32::from(scroll.handle.offset().y);
    let fill = (off / 28.).clamp(0., 1.);
    let tint = sticky.tint;
    let shown = ((off - sticky.reveal_at) / 36.).clamp(0., 1.);
    // leave room for back/forward (and the menu button in tiny windows)
    let left = if main_width() < 628. { 128. } else { 104. };
    let header = (fill > 0.01).then(|| {
        let (pbg, pfg) = (t.primary_bg, t.primary_fg);
        div()
            .id("sticky-header")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TOP_BAR))
            .bg(sticky.tint.map(|c| crate::color::mix(t.panel, c, 0.55)).unwrap_or(t.panel).opacity(fill))
            .border_b_1()
            .border_color(t.line.opacity(fill))
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(left))
            .pr(px(pad().max(20.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .opacity(shown)
                    .mt(px(8. * (1. - shown)))
                    .when_some(sticky.play.filter(|_| shown > 0.05), |d, (songs, source)| {
                        d.child(
                            div()
                                .id("sticky-play")
                                .size(px(34.))
                                .flex_none()
                                .rounded_full()
                                .bg(pbg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.88))
                                .child(crate::ui::kit::icon("play", 15., pfg))
                                .on_click(move |_, _, cx| {
                                    let (list, src) = ((*songs).clone(), source.clone());
                                    state::player(cx).update(cx, |p, cx| p.play_songs(list, 0, Some(src), false, cx));
                                }),
                        )
                    })
                    .child(div().min_w_0().truncate().text_size(px(17.)).font_weight(gpui::FontWeight::BOLD).text_color(t.text).child(sticky.title)),
            )
    });
    div()
        .relative()
        .size_full()
        .child(crate::ui::kit::scroll_page(
            id,
            scroll,
            div()
                .relative()
                .pt(px(TOP_BAR))
                // the cover's colour washing down behind the header
                .when_some(tint, |d, c| {
                    d.child(
                        div().absolute().top_0().left_0().right_0().h(px(440.)).bg(gpui::linear_gradient(
                            180.,
                            gpui::linear_color_stop(c.opacity(if t.dark { 0.5 } else { 0.7 }), 0.),
                            gpui::linear_color_stop(c.opacity(0.), 1.),
                        )
                        .color_space(gpui::ColorSpace::Oklab)),
                    )
                })
                .child(content),
        ))
        .children(header)
        .into_any_element()
}

/// Big header used by album, playlist and artist pages.
pub struct Hero {
    pub art: AnyElement,
    pub round: bool,
    pub kicker: String,
    pub title: String,
    pub subtitle: Option<AnyElement>,
    pub meta: String,
    /// Shown under the meta line (e.g. the quality badge).
    pub extra: Option<AnyElement>,
}

/// Side by side with a smaller cover when the panel is narrow, stacked only
/// when it's really narrow (so short windows aren't all header).
pub fn hero(h: Hero, window: &Window, cx: &App) -> impl IntoElement {
    let t = &crate::theme::theme(cx);
    let cw = f32::from(content_width(window, cx));
    let narrow = cw < 620.;
    let stack = cw < 430.;
    let art = if stack {
        150.
    } else if narrow {
        128.
    } else if cw > 1500. {
        240.
    } else {
        212.
    };
    div()
        .flex()
        .when(stack, |d| d.flex_col().items_start())
        .when(!stack, |d| d.items_end())
        .gap(px(if narrow { 18. } else { 28. }))
        .pt(px(18.))
        .pb(px(26.))
        .child(
            div()
                .size(px(art))
                .flex_none()
                .overflow_hidden()
                .when(h.round, |d| d.rounded_full())
                .when(!h.round, |d| d.rounded(px(10.)))
                .shadow_lg()
                .child(h.art),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .child(div().text_size(px(13.)).text_color(t.text_2).font_weight(gpui::FontWeight::MEDIUM).child(h.kicker))
                .child(
                    div()
                        .text_size(px(if narrow { 32. } else { 44. }))
                        .line_height(px(if narrow { 36. } else { 48. }))
                        .font_weight(gpui::FontWeight::EXTRA_BOLD)
                        .text_color(t.text)
                        .line_clamp(2)
                        .child(h.title),
                )
                .children(h.subtitle)
                .child(div().text_size(px(14.)).text_color(t.text_2).child(h.meta))
                .children(h.extra.map(|e| div().flex().ml(px(-7.)).mt(px(2.)).child(e))),
        )
}

/// Play / Shuffle buttons for a list of songs.
pub fn play_buttons(id: &str, songs: Arc<Vec<Song>>, source: String, t: &Theme) -> impl IntoElement {
    play_buttons_with(id, songs, source, None, t)
}

/// Play / Shuffle, then `extra` (e.g. the artist Radio button), then Download.
pub fn play_buttons_with(id: &str, songs: Arc<Vec<Song>>, source: String, extra: Option<gpui::AnyElement>, t: &Theme) -> impl IntoElement {
    let (a, b) = (songs.clone(), source.clone());
    div()
        .flex()
        .gap(px(12.))
        .mb(px(22.))
        .child(pill(format!("{id}-play"), Some("play"), "Play", true, t, move |_, _, cx| {
            let (s, src) = ((*a).clone(), b.clone());
            state::player(cx).update(cx, |p, cx| p.play_songs(s, 0, Some(src), false, cx));
        }))
        .child(pill(format!("{id}-shuffle"), Some("shuffle"), "Shuffle", false, t, {
            let songs = songs.clone();
            move |_, _, cx| {
                let (s, src) = ((*songs).clone(), source.clone());
                state::player(cx).update(cx, |p, cx| p.play_songs(s, 0, Some(src), true, cx));
            }
        }))
        .children(extra)
        .child({
            // download button: a check once everything is offline
            let all = !songs.is_empty() && songs.iter().all(|s| crate::offline::is_downloaded(&s.id));
            let busy = songs.iter().any(|s| crate::offline::progress(&s.id).is_some());
            let list = songs.clone();
            crate::ui::kit::icon_btn(
                format!("{id}-download"),
                if all {
                    "downloaded"
                } else if busy {
                    "refresh"
                } else {
                    "download"
                },
                20.,
                if all { t.accent } else { t.text_2 },
                t,
                move |_, _, cx| {
                    if all {
                        crate::ui::dialogs::ConfirmDialog::open(
                            "Remove downloads?",
                            "These songs will be deleted from this computer. They stay on your server.",
                            "Remove",
                            {
                                let ids: Vec<String> = list.iter().map(|s| s.id.clone()).collect();
                                move |cx| {
                                    crate::offline::remove(&ids);
                                    cx.refresh_windows();
                                }
                            },
                            cx,
                        );
                    } else {
                        state::download_songs((*list).clone(), cx);
                    }
                },
            )
        })
}

/// A vertically virtualised grid: only rows near the viewport are built.
#[derive(Clone, Default)]
pub struct GridGeometry(Rc<Cell<f32>>);

pub fn virtual_grid(
    count: usize,
    cols: usize,
    row_h: f32,
    scroll: &SmoothScroll,
    geo: &GridGeometry,
    mut item: impl FnMut(usize) -> AnyElement,
) -> AnyElement {
    let rows = count.div_ceil(cols.max(1));
    let view_h = f32::from(scroll.handle.bounds().size.height).max(800.);
    let top = -f32::from(scroll.handle.offset().y) - geo.0.get();
    let first = ((top - 600.) / row_h).floor().max(0.) as usize;
    let last = (((top + view_h + 600.) / row_h).ceil().max(0.) as usize).min(rows);

    let cell = geo.0.clone();
    let handle = scroll.handle.clone();
    let measure = canvas(
        move |b: Bounds<Pixels>, _, _| {
            let c = handle.bounds();
            cell.set(f32::from(b.origin.y) - f32::from(c.origin.y) - f32::from(handle.offset().y));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size(px(1.));

    let mut out = Vec::new();
    for r in first..last {
        let mut row = div().absolute().left_0().right_0().top(px(r as f32 * row_h)).flex().gap(px(18.));
        for c in 0..cols {
            let i = r * cols + c;
            if i < count {
                row = row.child(item(i));
            }
        }
        out.push(row.into_any_element());
    }
    div().relative().w_full().h(px(rows as f32 * row_h)).child(measure).children(out).into_any_element()
}

pub fn page_title(title: &str, t: &Theme) -> impl IntoElement {
    div().pt(px(14.)).pb(px(22.)).text_size(px(32.)).font_weight(gpui::FontWeight::EXTRA_BOLD).text_color(t.text).child(title.to_string())
}
