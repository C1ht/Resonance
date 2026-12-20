//! Small shared building blocks: icons, buttons, covers, cards, the smooth
//! wheel scroller and formatting helpers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ElementId, EntityId, Hsla, IntoElement, ObjectFit, ParentElement, Pixels, ScrollDelta, ScrollEvent,
    ScrollHandle, SharedString, Styled, StyledImage, Window, canvas, div, img, point, prelude::*, px, svg,
};

use crate::api::{Album, Artist, Playlist};
use crate::state::{self, Route};
use crate::theme::{Theme, theme};

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

pub fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".into();
    }
    let s = secs as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn fmt_long(secs: u32) -> String {
    let m = secs / 60;
    if m >= 60 { format!("{} hr {} min", m / 60, m % 60) } else { format!("{m} min") }
}

pub fn plural(n: u32, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

// ---------------------------------------------------------------------------
// Icons & buttons
// ---------------------------------------------------------------------------

/// An icon whose stroke matches medium-weight text (the UI's default).
/// The app's font: Mona Sans, with sans-serif fallbacks for the scripts it doesn't cover
/// (Cyrillic, Greek, Vietnamese…). Without the list, GPUI fell back to a serif face there.
/// Families that aren't installed are skipped; CJK, Arabic etc. still go through the system's
/// per-script fallback after these.
pub fn app_font() -> gpui::Font {
    let fallbacks = ["Noto Sans", "Inter", "Adwaita Sans", "Cantarell", "Ubuntu", "Roboto", "Open Sans", "DejaVu Sans", "Liberation Sans"];
    gpui::Font {
        family: "Mona Sans".into(),
        fallbacks: Some(gpui::FontFallbacks::from_fonts(fallbacks.iter().map(|f| f.to_string()).collect())),
        ..gpui::font("Mona Sans")
    }
}

pub fn icon(name: &str, size: f32, color: Hsla) -> gpui::Svg {
    icon_w(name, size, color, gpui::FontWeight::MEDIUM)
}

/// Stroke width (in the icons' 24-unit box) that matches the stem of text
/// of `weight` set at the icon's optical size (about 0.76 × the icon), so an
/// icon beside a label reads as the same weight. Regular ≈ 1.55,
/// medium ≈ 1.8, semibold ≈ 2.05, bold ≈ 2.3.
pub fn stroke_for(weight: gpui::FontWeight) -> f32 {
    let stem = 0.085 + (weight.0 - 400.) / 100. * 0.0135; // stem / em for Mona Sans
    ((24. * 0.76 * stem) * 20.).round() / 20.
}

/// An icon drawn at the stroke weight of the text it sits with. The asset
/// loader rewrites the SVG's stroke-width for `icons/<name>@<w>.svg`.
pub fn icon_w(name: &str, size: f32, color: Hsla, weight: gpui::FontWeight) -> gpui::Svg {
    svg().path(SharedString::from(format!("icons/{name}@{}.svg", stroke_for(weight)))).size(px(size)).flex_none().text_color(color)
}

struct Swap {
    cur: String,
    prev: Option<String>,
    at: Instant,
    generation: u64,
}

thread_local! {
    static SWAPS: RefCell<std::collections::HashMap<String, Swap>> = RefCell::new(Default::default());
}

const SWAP_SECS: f32 = 0.22;

/// An icon that, when its glyph changes (play ↔ pause, heart ↔ filled…),
/// blurs the old one out and the new one in with a slight scale, instead of
/// snapping. `key` identifies the slot across frames.
pub fn swap_icon(key: &str, name: &str, size: f32, color: Hsla) -> AnyElement {
    swap_icon_w(key, name, size, color, gpui::FontWeight::MEDIUM)
}

/// [`swap_icon`] at the stroke weight of a given text weight.
pub fn swap_icon_w(key: &str, name: &str, size: f32, color: Hsla, weight: gpui::FontWeight) -> AnyElement {
    let (prev, generation, fresh) = SWAPS.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry(key.to_string()).or_insert_with(|| Swap { cur: name.to_string(), prev: None, at: Instant::now(), generation: 0 });
        if e.cur != name {
            e.prev = Some(std::mem::replace(&mut e.cur, name.to_string()));
            e.at = Instant::now();
            e.generation += 1;
        }
        (e.prev.clone(), e.generation, e.at.elapsed().as_secs_f32() < SWAP_SECS)
    });
    let slot = || div().relative().size(px(size)).flex_none();
    let Some(prev) = prev.filter(|_| fresh) else {
        return slot().child(icon_w(name, size, color, weight)).into_any_element();
    };
    // a glyph with a fake blur: a ring of faint offset copies around it
    let blurred = move |name: String, blur: f32, alpha: f32, scale: f32| {
        let s = size * scale;
        let at = |dx: f32, dy: f32, a: f32| {
            div().absolute().inset_0().flex().items_center().justify_center().left(px(dx)).top(px(dy)).child(icon_w(
                &name,
                s,
                color.opacity(a),
                weight,
            ))
        };
        let mut layer = div().absolute().inset_0();
        if blur < 0.15 {
            return layer.child(at(0., 0., alpha));
        }
        // seven copies whose overlap adds up to `alpha`
        let per = 1. - (1. - alpha.min(0.98)).powf(1. / 7.);
        layer = layer.child(at(0., 0., per));
        for k in 0..6 {
            let a = k as f32 / 6. * std::f32::consts::TAU;
            layer = layer.child(at(a.cos() * blur, a.sin() * blur, per));
        }
        layer
    };
    let ease = |f: f32| 1. - (1. - f).powi(3);
    use gpui::AnimationExt as _;
    let anim = gpui::Animation::new(std::time::Duration::from_secs_f32(SWAP_SECS));
    let id = |tag: &str| ElementId::Name(format!("{key}-{tag}-{generation}").into());
    let (out_name, in_name) = (prev, name.to_string());
    slot()
        .child(div().absolute().inset_0().with_animation(id("out"), anim.clone(), move |el, f| {
            let f = ease(f);
            el.child(blurred(out_name.clone(), f * size * 0.09, 1. - f, 1. - 0.25 * f))
        }))
        .child(div().absolute().inset_0().with_animation(id("in"), anim, move |el, f| {
            let f = ease(f);
            el.child(blurred(in_name.clone(), (1. - f) * size * 0.09, f, 0.75 + 0.25 * f))
        }))
        .into_any_element()
}

/// A small tooltip: what a button does, plus its keyboard shortcut.
pub struct Tip(SharedString, Option<SharedString>);

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(9.))
            .py(px(5.))
            .rounded(px(7.))
            .bg(t.menu_bg)
            .border_1()
            .border_color(t.border_hi)
            .shadow_lg()
            .text_size(px(12.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(t.text)
            .child(self.0.clone())
            .when_some(self.1.clone(), |d, k| {
                d.child(div().px(px(5.)).rounded(px(4.)).bg(t.input_bg).text_size(px(11.5)).text_color(t.text_2).child(k))
            })
    }
}

/// Tooltip builder for `.tooltip(…)`.
pub fn tip(label: impl Into<SharedString>, key: Option<&'static str>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let label = label.into();
    move |_, cx| cx.new(|_| Tip(label.clone(), key.map(SharedString::from))).into()
}

/// Labels for icon-only buttons, by id, so every one explains itself on hover.
fn button_tip(id: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match id {
        "shuffle" | "np-shuffle" => ("Shuffle", Some("S")),
        "repeat" | "np-repeat" => ("Repeat", Some("R")),
        "prev" | "np-prev" | "mini-prev" => ("Previous", Some("Shift ←")),
        "next" | "np-next" | "mini-next" => ("Next", Some("Shift →")),
        "pb-lyrics" => ("Lyrics", Some("L")),
        "pb-queue" => ("Up next", Some("Q")),
        "pb-volume" => ("Volume", Some("M mutes")),
        "vol-mute" => ("Mute", Some("M")),
        "pb-device" => ("Audio output", None),
        "np-heart" => ("Favourite", None),
        "back" => ("Back", Some("Alt ←")),
        "fwd" => ("Forward", Some("Alt →")),
        "menu" => ("Menu", None),
        "rail-expand" => ("Show sidebar", Some("Ctrl B")),
        "collapse" => ("Hide sidebar", Some("Ctrl B")),
        "logout" => ("Switch server or log out", None),
        "settings" => ("Settings", None),
        "theme" => ("Light / dark", None),
        "new-playlist" => ("New playlist", None),
        "np-close" => ("Close", Some("Esc")),
        "pl-more" => ("More", None),
        "pb-sleep" => ("Sleep timer", None),
        "q-save" => ("Save as playlist", None),
        "np-mute" => ("Mute", Some("M")),
        "np-max" => ("Max volume", None),
        "search-clear" | "adder-clear" => ("Clear search", None),
        "pb-more" | "mini-more" => ("More: speed, quality, output…", None),
        _ => return None,
    })
}

/// A round icon button with a hover background.
pub fn icon_btn(
    id: impl Into<ElementId>,
    name: &str,
    size: f32,
    color: Hsla,
    t: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let hover = t.hover;
    let id: ElementId = id.into();
    let key = id.to_string();
    let tooltip = button_tip(&key);
    div()
        .id(id)
        .when_some(tooltip, |d, (label, k)| d.tooltip(tip(label, k)))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size + 16.))
        .rounded_full()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(swap_icon(&format!("btn-{key}"), name, size, color))
        .on_click(on_click)
}

/// Pill button (white "Play" style when `primary`).
pub fn pill(
    id: impl Into<ElementId>,
    icon_name: Option<&str>,
    label: &str,
    primary: bool,
    t: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let (bg, fg, hover) =
        if primary { (t.primary_bg, t.primary_fg, t.primary_bg.opacity(0.88)) } else { (t.secondary_bg, t.text, t.secondary_hover) };
    let id: ElementId = id.into();
    let key = format!("pill-{id}");
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(40.))
        .px(px(20.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_size(px(14.5))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        // stroke matches the semibold label; Play ↔ Pause swaps with a blur
        .when_some(icon_name, |d, n| d.child(swap_icon_w(&key, n, 16., fg, gpui::FontWeight::SEMIBOLD)))
        .child(label.to_string())
        .on_click(on_click)
}

// ---------------------------------------------------------------------------
// Covers
// ---------------------------------------------------------------------------

/// Album/artist artwork filling its parent. GPUI doesn't clip children to a
/// parent's rounded corners, so the image (and placeholder) carry the radius.
pub fn cover(id: Option<&str>, size: u32, radius: f32, cx: &App) -> AnyElement {
    let t = theme(cx);
    let r = px(radius);
    let placeholder = move || {
        div().size_full().rounded(r).bg(t.panel_2).flex().items_center().justify_center().child(icon("music", 28., t.text_3)).into_any_element()
    };
    if let Some(path) = id.and_then(crate::offline::local_cover) {
        return img(path)
            .image_cache(&super::cover_cache::get(cx))
            .size_full()
            .rounded(r)
            .object_fit(ObjectFit::Cover)
            .with_fallback(placeholder)
            .into_any_element();
    }
    match (id, state::client(cx)) {
        (Some(id), Some(c)) => img(c.cover_url(id, size))
            .image_cache(&super::cover_cache::get(cx))
            .size_full()
            .rounded(r)
            .object_fit(ObjectFit::Cover)
            .with_fallback(placeholder)
            .with_loading(move || div().size_full().rounded(r).bg(t.panel_2).into_any_element())
            .into_any_element(),
        _ => placeholder(),
    }
}

/// A mosaic tile: only its outer corner (0 = top-left, 1 = top-right,
/// 2 = bottom-left, 3 = bottom-right) is rounded.
pub fn cover_corners(id: Option<&str>, size: u32, corner: usize, radius: f32, cx: &App) -> AnyElement {
    let t = theme(cx);
    let r = px(radius);
    fn round<E: Styled>(e: E, corner: usize, r: Pixels) -> E {
        match corner {
            0 => e.rounded_tl(r),
            1 => e.rounded_tr(r),
            2 => e.rounded_bl(r),
            _ => e.rounded_br(r),
        }
    }
    match (id, state::client(cx)) {
        (Some(id), Some(c)) => {
            round(img(c.cover_url(id, size)).image_cache(&super::cover_cache::get(cx)).size_full().object_fit(ObjectFit::Cover), corner, r)
                .with_loading(move || round(div().size_full().bg(t.panel_2), corner, r).into_any_element())
                .with_fallback(move || round(div().size_full().bg(t.panel_2), corner, r).into_any_element())
                .into_any_element()
        }
        _ => round(div().size_full().bg(t.panel_2), corner, r).into_any_element(),
    }
}

/// Artist credit as links: with several artists ("A & B", "A feat. B") each
/// name opens its own page and the joining words stay as plain text.
/// Shared slot an element's bounds get written into each frame.
pub type BoundsCell = Rc<Cell<Option<Bounds<Pixels>>>>;

/// An invisible overlay (put it in a `.relative()` parent) that records the
/// parent's window bounds, so a click handler can anchor a popover to it.
pub fn probe(cell: BoundsCell) -> impl IntoElement {
    canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// A song's artists, each name its own link.
/// A song title that opens the song's album. Pass the styled text; only its letters are the link
/// (it sits in a flex row), and the click doesn't reach the row or card underneath.
pub fn title_link(id: impl Into<SharedString>, album_id: Option<&str>, text: gpui::Div) -> AnyElement {
    let album_id = album_id.map(str::to_string);
    let link = text.id(ElementId::Name(id.into())).min_w_0().when_some(album_id, |d, a| {
        d.cursor_pointer().hover(|s| s.underline()).on_click(move |_, _, cx| {
            cx.stop_propagation();
            state::navigate(Route::Album(a.clone()), cx);
        })
    });
    div().max_w_full().min_w_0().flex().child(link).into_any_element()
}

pub fn artist_links(id: &str, song: &crate::api::Song, size: f32, color: Hsla) -> AnyElement {
    names_links(id, song.artist_name(), &song.artists, song.artist_id.as_deref(), size, color)
}

/// An album's artists, each name its own link (falls back to the songs'
/// album artists when the album itself doesn't list them).
pub fn album_artist_links(id: &str, album: &Album, size: f32, color: Hsla) -> AnyElement {
    let refs = if album.artists.is_empty() { album.song.first().map(|s| s.album_artists.clone()).unwrap_or_default() } else { album.artists.clone() };
    names_links(id, album.artist_name(), &refs, album.artist_id.as_deref(), size, color)
}

/// Artist names as separate links: walks the display text ("A & B feat. C")
/// and turns each credited artist into its own link; separators stay text.
/// Each link only covers its own letters.
pub fn names_links(id: &str, display: &str, artists: &[crate::api::ArtistRef], fallback_id: Option<&str>, size: f32, color: Hsla) -> AnyElement {
    let link = |key: String, name: String, artist_id: Option<String>| {
        div()
            .id(ElementId::Name(key.into()))
            .flex_none()
            .when(artist_id.is_some(), |d| d.cursor_pointer().hover(|s| s.underline()))
            .on_click(move |_, _, cx| {
                if let Some(a) = &artist_id {
                    cx.stop_propagation();
                    state::navigate(Route::Artist(a.clone()), cx);
                }
            })
            .child(name)
    };
    let text = |s: String| div().flex_none().whitespace_nowrap().child(s).into_any_element();
    let mut parts: Vec<AnyElement> = Vec::new();
    if artists.len() < 2 {
        // one artist: the whole name (or the one credited inside it) is the link
        let (aid, name) = match artists.first() {
            Some(a) => (Some(a.id.clone()), a.name.clone()),
            None => (fallback_id.map(str::to_string), display.to_string()),
        };
        match display.find(&name).filter(|_| name != display && !name.is_empty()) {
            Some(pos) => {
                if pos > 0 {
                    parts.push(text(display[..pos].to_string()));
                }
                parts.push(link(format!("{id}-a0"), name.clone(), aid).flex_shrink_1().min_w_0().truncate().into_any_element());
                let rest = &display[pos + name.len()..];
                if !rest.is_empty() {
                    parts.push(text(rest.to_string()));
                }
            }
            None => parts.push(link(format!("{id}-a0"), display.to_string(), aid).flex_shrink_1().min_w_0().truncate().into_any_element()),
        }
    } else {
        let mut rest = display;
        for (k, a) in artists.iter().enumerate() {
            match rest.find(&a.name) {
                Some(pos) => {
                    if pos > 0 {
                        parts.push(text(rest[..pos].to_string()));
                    }
                    parts.push(link(format!("{id}-a{k}"), a.name.clone(), Some(a.id.clone())).into_any_element());
                    rest = &rest[pos + a.name.len()..];
                }
                None => {
                    if !parts.is_empty() {
                        parts.push(text(", ".into()));
                    }
                    parts.push(link(format!("{id}-a{k}"), a.name.clone(), Some(a.id.clone())).into_any_element());
                }
            }
        }
        if !rest.is_empty() {
            parts.push(text(rest.to_string()));
        }
    }
    div()
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(size))
        .text_color(color)
        .children(parts)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Sections & cards
// ---------------------------------------------------------------------------

pub fn section_head(title: &str, t: &Theme, right: Option<AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .mb(px(14.))
        .child(div().text_size(px(21.)).font_weight(gpui::FontWeight::BOLD).text_color(t.text).child(title.to_string()))
        .children(right)
}

/// What a card's hover play button does.
pub type CardPlay = Rc<dyn Fn(&mut App)>;

/// The round play button that appears on a card's cover when hovered (the
/// whole card opens the item; this plays it straight away).
pub fn card_play_fab(id: ElementId, size: f32, t: &Theme, on_play: CardPlay) -> impl IntoElement {
    div()
        .id(id)
        .absolute()
        .right(px(8.))
        .bottom(px(8.))
        .size(px(size))
        .rounded_full()
        .bg(t.primary_bg)
        .flex()
        .items_center()
        .justify_center()
        .shadow_lg()
        .cursor_pointer()
        .invisible()
        .group_hover("card", |s| s.visible())
        .hover(|s| s.opacity(0.9))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_play(cx)
        })
        .child(icon("play", size * 0.4, t.primary_fg))
}

fn card_shell(
    id: ElementId,
    width: Pixels,
    art: AnyElement,
    round: bool,
    title: String,
    subtitle: AnyElement,
    play: Option<CardPlay>,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let fab_id = ElementId::Name(format!("{id}-play").into());
    let shade = gpui::black().opacity(if t.dark { 0.18 } else { 0.1 });
    let w = f32::from(width);
    div()
        .id(id)
        .group("card")
        .flex()
        .flex_col()
        .flex_none()
        .w(width)
        .cursor_pointer()
        .child(
            div()
                .relative()
                .w(width)
                .h(width)
                .child(div().size_full().overflow_hidden().when(round, |d| d.rounded_full()).when(!round, |d| d.rounded(px(8.))).child(art))
                // a light shade on hover says "this opens"
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .when(round, |d| d.rounded_full())
                        .when(!round, |d| d.rounded(px(8.)))
                        .group_hover("card", move |s| s.bg(shade)),
                )
                .when_some(play, |d, f| d.child(card_play_fab(fab_id, (w * 0.24).clamp(34., 46.), t, f))),
        )
        .child(
            div()
                .mt(px(9.))
                .text_size(px(14.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(t.text)
                .truncate()
                .when(round, |d| d.text_center())
                .child(title),
        )
        .child(div().text_size(px(13.5)).text_color(t.text_2).truncate().when(round, |d| d.text_center()).child(subtitle))
}

/// Fetches songs for a card's play button, then plays them.
fn play_fetched(cx: &mut App, label: String, fetch: impl FnOnce(&crate::api::Client) -> anyhow::Result<Vec<crate::api::Song>> + Send + 'static) {
    state::spawn_app(cx, fetch, move |songs, cx| {
        if songs.is_empty() {
            return state::toast("Nothing to play", cx);
        }
        state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(label), false, cx));
    });
}

fn plain(s: String) -> AnyElement {
    div().child(s).into_any_element()
}

pub fn album_card(a: &Album, width: Pixels, cx: &App) -> AnyElement {
    let t = theme(cx);
    let id = a.id.clone();
    // artist names link to their pages; the rest of the card opens the album
    let sub = div()
        .flex()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(album_artist_links(&format!("album-{}-ar", a.id), a, 13.5, t.text_2))
        .when_some(a.year.filter(|y| *y > 0), |d, y| d.child(div().flex_none().child(format!(" · {y}"))))
        .into_any_element();
    let menu_album = a.clone();
    let play: CardPlay = {
        let (id, name) = (a.id.clone(), a.name.clone());
        Rc::new(move |cx| {
            let id = id.clone();
            play_fetched(cx, name.clone(), move |c| Ok(c.album(&id)?.song))
        })
    };
    card_shell(
        ElementId::Name(format!("album-{}", a.id).into()),
        width,
        cover(a.cover_art.as_deref(), 300, 8., cx),
        false,
        a.name.clone(),
        sub,
        Some(play),
        &t,
    )
    .on_mouse_down(gpui::MouseButton::Right, move |ev, _, cx| {
        let items = crate::ui::menu::album_items(&menu_album, cx);
        state::open_menu(ev.position, items, cx);
    })
    .on_click(move |_, _, cx| state::navigate(Route::Album(id.clone()), cx))
    .into_any_element()
}

pub fn artist_card(a: &Artist, width: Pixels, cx: &App) -> AnyElement {
    let t = theme(cx);
    let id = a.id.clone();
    let sub = a.album_count.map(|n| plural(n, "album")).unwrap_or_else(|| "Artist".into());
    let art_id = a.cover_art.clone().unwrap_or_else(|| a.id.clone());
    let play: CardPlay = {
        let name = a.name.clone();
        Rc::new(move |cx| {
            let n = name.clone();
            play_fetched(cx, format!("{name} top songs"), move |c| c.top_songs(&n, 20))
        })
    };
    card_shell(
        ElementId::Name(format!("artist-{}", a.id).into()),
        width,
        cover(Some(&art_id), 300, 999., cx),
        true,
        a.name.clone(),
        plain(sub),
        Some(play),
        &t,
    )
    .on_mouse_down(gpui::MouseButton::Right, {
        let a = a.clone();
        move |ev, _, cx| state::open_menu(ev.position, crate::ui::menu::artist_items(&a), cx)
    })
    .on_click(move |_, _, cx| state::navigate(Route::Artist(id.clone()), cx))
    .into_any_element()
}

pub fn playlist_card(p: &Playlist, width: Pixels, cx: &App) -> AnyElement {
    let t = theme(cx);
    let id = p.id.clone();
    card_shell(
        ElementId::Name(format!("pl-{}", p.id).into()),
        width,
        cover(p.cover_art.as_deref(), 300, 8., cx),
        false,
        p.name.clone(),
        plain(plural(p.song_count, "song")),
        Some({
            let (id, name) = (p.id.clone(), p.name.clone());
            Rc::new(move |cx: &mut App| {
                let id = id.clone();
                play_fetched(cx, name.clone(), move |c| Ok(c.playlist(&id)?.entry))
            })
        }),
        &t,
    )
    .on_mouse_down(gpui::MouseButton::Right, {
        let p = p.clone();
        move |ev, _, cx| state::open_menu(ev.position, crate::ui::menu::playlist_items(&p), cx)
    })
    .on_click(move |_, _, cx| state::navigate(Route::Playlist(id.clone()), cx))
    .into_any_element()
}

/// Card width so `cols` cards (with 18px gaps) fill `avail`.
pub fn card_width(avail: Pixels, min: f32) -> (usize, Pixels) {
    // cards shrink a little in small windows and grow on big screens, so a
    // phone-sized window still fits two and an ultrawide doesn't get confetti
    let min = min * (f32::from(avail) / 1300.).clamp(0.82, 1.35);
    let w = f32::from(avail).max(min);
    let cols = ((w + 18.) / (min + 18.)).floor().max(1.) as usize;
    (cols, px((w - 18. * (cols as f32 - 1.)) / cols as f32))
}

/// A horizontally scrolling row of cards.
pub fn card_row(id: impl Into<ElementId>, cards: Vec<AnyElement>) -> impl IntoElement {
    div().id(id.into()).flex().gap(px(18.)).overflow_x_scroll().restrict_scroll_to_axis().children(cards)
}

/// Placeholder while a page loads: the shape of what's coming (a few rows of
/// cover + two lines), gently pulsing, instead of a "Loading…" label.
pub fn loading(t: &Theme) -> AnyElement {
    use gpui::AnimationExt as _;
    let block = t.panel_2;
    let bar = t.text.opacity(if t.dark { 0.07 } else { 0.06 });
    let rows = (0..7).map(move |i| {
        let w1 = [62., 48., 70., 55., 66., 44., 58.][i];
        div().h(px(54.)).flex().items_center().gap(px(14.)).px(px(12.)).child(div().size(px(40.)).flex_none().rounded(px(5.)).bg(block)).child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(div().h(px(11.)).w(gpui::relative(w1 / 100. * 0.6)).rounded_full().bg(bar))
                .child(div().h(px(9.)).w(gpui::relative(w1 / 100. * 0.35)).rounded_full().bg(bar)),
        )
    });
    div()
        .w_full()
        .pt(px(24.))
        .flex()
        .flex_col()
        .children(rows)
        .with_animation("skeleton-pulse", gpui::Animation::new(std::time::Duration::from_millis(1400)).repeat(), |el, k| {
            el.opacity(0.55 + 0.45 * (0.5 - 0.5 * (k * std::f32::consts::TAU).cos()))
        })
        .into_any_element()
}

pub fn failed(msg: &str, t: &Theme) -> AnyElement {
    div()
        .w_full()
        .h(px(240.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .items_center()
        .justify_center()
        .child(div().text_color(t.text).font_weight(gpui::FontWeight::SEMIBOLD).child("Couldn't load this"))
        .child(div().text_color(t.text_2).text_size(px(13.)).child(msg.to_string()))
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Smooth wheel scrolling
// ---------------------------------------------------------------------------

/// Mouse-wheel notches arrive as whole "lines"; applied directly they jump.
/// This glides to the target over a few frames with a frame-rate independent
/// ease (identical at 60 Hz or 240 Hz). Touchpad (pixel) deltas follow the
/// finger directly.
#[derive(Clone)]
pub struct SmoothScroll {
    pub handle: ScrollHandle,
    st: Rc<RefCell<Glide>>,
}

struct Glide {
    target: f32,
    animating: bool,
    last: Instant,
    view: Option<EntityId>,
    /// A programmatic glide (from, to, start, duration): eased over a fixed time.
    timed: Option<(f32, f32, Instant, f32)>,
    /// When the user last scrolled with the wheel/touchpad.
    user_at: Option<Instant>,
    /// Scrollbar thumb drag: (pointer y at grab, scroll offset at grab).
    bar_drag: Option<(f32, f32)>,
}

const NOTCH: f32 = 110.;
const TAU: f32 = 0.085;

impl Default for SmoothScroll {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScroll {
    pub fn new() -> Self {
        Self {
            handle: ScrollHandle::new(),
            st: Rc::new(RefCell::new(Glide {
                target: 0.,
                animating: false,
                last: Instant::now(),
                view: None,
                timed: None,
                user_at: None,
                bar_drag: None,
            })),
        }
    }

    fn max(&self) -> f32 {
        f32::from(self.handle.max_offset().y).max(0.)
    }

    /// Returns true when the event was consumed.
    pub fn on_wheel(&self, ev: &ScrollEvent, cx: &mut App) -> bool {
        let mut g = self.st.borrow_mut();
        let cur = self.handle.offset();
        g.timed = None;
        match ev.delta {
            ScrollDelta::Lines(d) => {
                if d.y.abs() < d.x.abs() || ev.modifiers.shift {
                    return false;
                }
                g.user_at = Some(Instant::now());
                if !g.animating {
                    g.target = f32::from(cur.y);
                }
                g.target = (g.target + d.y * NOTCH).clamp(-self.max(), 0.);
                if !g.animating {
                    g.animating = true;
                    g.last = Instant::now();
                }
            }
            ScrollDelta::Pixels(d) => {
                if d.y.abs() < d.x.abs() {
                    return false;
                }
                g.user_at = Some(Instant::now());
                let y = (f32::from(cur.y) + f32::from(d.y)).clamp(-self.max(), 0.);
                self.handle.set_offset(point(cur.x, px(y)));
                g.target = y;
                g.animating = false;
            }
        }
        if let Some(v) = g.view {
            cx.notify(v);
        }
        true
    }

    /// Advance the glide; call at the top of the owning view's `render`.
    pub fn tick(&self, view: EntityId, window: &mut Window) {
        let mut g = self.st.borrow_mut();
        g.view = Some(view);
        // keep drawing while the scrollbar fades out
        if g.user_at.is_some_and(|t| t.elapsed().as_secs_f32() < BAR_SHOW + BAR_FADE) {
            window.request_animation_frame();
        }
        if let Some((from, to, start, dur)) = g.timed {
            let p = (start.elapsed().as_secs_f32() / dur).min(1.);
            let e = 1. - (1. - p).powi(4); // ease-out quart
            let to = to.clamp(-self.max(), 0.);
            let cur = self.handle.offset();
            self.handle.set_offset(point(cur.x, px(from + (to - from) * e)));
            if p < 1. {
                window.request_animation_frame();
            } else {
                g.timed = None;
            }
            return;
        }
        if !g.animating {
            return;
        }
        let now = Instant::now();
        let dt = now.duration_since(g.last).as_secs_f32().min(0.064);
        g.last = now;
        let cur = self.handle.offset();
        let target = g.target.clamp(-self.max(), 0.);
        let mut y = f32::from(cur.y);
        y += (target - y) * (1. - (-dt / TAU).exp());
        if (target - y).abs() < 0.5 {
            y = target;
            g.animating = false;
        }
        self.handle.set_offset(point(cur.x, px(y)));
        if g.animating {
            window.request_animation_frame();
        }
    }

    /// Glide so that content position `y` (px from the top) is at the top of
    /// the viewport, eased over `secs`.
    pub fn glide_to(&self, y: f32, secs: f32) {
        let mut g = self.st.borrow_mut();
        let from = f32::from(self.handle.offset().y);
        let to = (-y).clamp(-self.max(), 0.);
        if (to - from).abs() < 1. {
            return;
        }
        g.animating = false;
        g.timed = Some((from, to, Instant::now(), secs));
    }

    /// Jump straight to content position `y`.
    pub fn jump_to(&self, y: f32) {
        let mut g = self.st.borrow_mut();
        g.animating = false;
        g.timed = None;
        let cur = self.handle.offset();
        self.handle.set_offset(point(cur.x, px((-y).clamp(-self.max(), 0.))));
    }

    /// Seconds since the user last scrolled this, if ever.
    pub fn since_user_scroll(&self) -> Option<f32> {
        self.st.borrow().user_at.map(|t| t.elapsed().as_secs_f32())
    }

    pub fn clear_user_scroll(&self) {
        self.st.borrow_mut().user_at = None;
    }

    pub fn reset(&self) {
        self.handle.set_offset(point(px(0.), px(0.)));
        self.st.borrow_mut().animating = false;
    }
}

/// Seconds the scrollbar stays after scrolling, then fades over `BAR_FADE`.
const BAR_SHOW: f32 = 0.9;
const BAR_FADE: f32 = 0.5;

/// A vertically scrolling page body with smooth wheel scrolling and an
/// overlay scrollbar (appears while scrolling or on hover; draggable).
pub fn scroll_page(id: impl Into<ElementId>, scroll: &SmoothScroll, content: impl IntoElement) -> impl IntoElement {
    div().relative().size_full().child(scroll_page_bare(id, scroll, content)).child(scrollbar(scroll))
}

/// [`scroll_page`] without the scrollbar (the lyrics view).
pub fn scroll_page_bare(id: impl Into<ElementId>, scroll: &SmoothScroll, content: impl IntoElement) -> impl IntoElement {
    let s = scroll.clone();
    div().id(id.into()).size_full().overflow_y_scroll().track_scroll(&scroll.handle).child(
        div()
            .w_full()
            .on_scroll(move |ev, _, cx| {
                if s.on_wheel(ev, cx) {
                    cx.stop_propagation();
                }
            })
            .child(content),
    )
}

fn scrollbar(scroll: &SmoothScroll) -> AnyElement {
    let h = &scroll.handle;
    let view_h = f32::from(h.bounds().size.height);
    let max = f32::from(h.max_offset().y).max(0.);
    if max < 2. || view_h < 40. {
        return div().into_any_element();
    }
    let off = (-f32::from(h.offset().y)).clamp(0., max);
    let inset = 4.;
    let track = view_h - inset * 2.;
    let thumb = (track * view_h / (view_h + max)).max(32.).min(track);
    let top = inset + (track - thumb) * off / max;
    let (dragging, since) = {
        let g = scroll.st.borrow();
        (g.bar_drag.is_some(), g.user_at.map(|t| t.elapsed().as_secs_f32()))
    };
    let shown = if dragging { 1. } else { since.map(|s| (1. - (s - BAR_SHOW) / BAR_FADE).clamp(0., 1.)).unwrap_or(0.) };
    let grey = |a: f32| crate::color::oklcha(0.62, 0., 0., a);
    let (s_down, s_paint) = (scroll.clone(), scroll.clone());
    div()
        .id("scrollbar")
        .group("scrollbar")
        .absolute()
        .top_0()
        .right_0()
        .bottom_0()
        .w(px(12.))
        .child(
            div()
                .id("scrollbar-thumb")
                .absolute()
                .top(px(top))
                .right(px(3.))
                .w(px(6.))
                .h(px(thumb))
                .rounded_full()
                .bg(grey(if dragging { 0.6 } else { 0.38 }))
                .opacity(shown)
                .group_hover("scrollbar", |st| st.opacity(1.))
                .hover(move |st| st.bg(grey(0.55)))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    let off = -f32::from(s_down.handle.offset().y);
                    s_down.st.borrow_mut().bar_drag = Some((f32::from(ev.position.y), off));
                    if let Some(v) = s_down.st.borrow().view {
                        cx.notify(v);
                    }
                    let _ = window;
                }),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    // follow the pointer anywhere while dragging the thumb
                    let s = s_paint.clone();
                    window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, _, _, cx| {
                        let drag = s.st.borrow().bar_drag;
                        if let Some((y0, off0)) = drag {
                            let max = s.max();
                            let per_px = (view_h + max) / track.max(1.); // content px per thumb px
                            let y = (off0 + (f32::from(ev.position.y) - y0) * per_px).clamp(0., max);
                            let cur = s.handle.offset();
                            s.handle.set_offset(point(cur.x, px(-y)));
                            {
                                let mut g = s.st.borrow_mut();
                                g.animating = false;
                                g.timed = None;
                                g.target = -y;
                                g.user_at = Some(Instant::now());
                            }
                            // the page (a cached view) re-renders its rows and the thumb
                            if let Some(v) = s.st.borrow().view {
                                cx.notify(v);
                            }
                        }
                    });
                    let s = s_paint.clone();
                    window.on_mouse_event(move |_: &gpui::MouseUpEvent, _, _, cx| {
                        if s.st.borrow_mut().bar_drag.take().is_some() {
                            s.st.borrow_mut().user_at = Some(Instant::now());
                            if let Some(v) = s.st.borrow().view {
                                cx.notify(v);
                            }
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
        .into_any_element()
}

/// Smoothed band levels shared by every playing-bars widget this frame.
struct Meter {
    shown: [f32; 4],
    /// slowly decaying recent peak per band, so quiet and loud songs both move
    peak: [f32; 4],
    /// slow running average per band: a level well above it is a beat
    avg: [f32; 4],
    last: Instant,
}

thread_local! {
    static METER: RefCell<Meter> = RefCell::new(Meter { shown: [0.; 4], peak: [1e-3; 4], avg: [1e-3; 4], last: Instant::now() });
}

fn meter_levels() -> [f32; 4] {
    METER.with(|m| {
        let mut m = m.borrow_mut();
        let dt = m.last.elapsed().as_secs_f32();
        if dt < 0.004 {
            return m.shown; // already updated this frame
        }
        m.last = Instant::now();
        let dt = dt.min(0.1);
        let raw = crate::audio::levels();
        for k in 0..4 {
            let decayed = m.peak[k] * (-dt / 2.5).exp();
            m.peak[k] = raw[k].max(decayed).max(2e-3);
            m.avg[k] += (raw[k] - m.avg[k]) * (1. - (-dt / 0.6).exp());
            // part loudness, part "beat" (how far above its recent average the band jumps)
            let level = (raw[k] / m.peak[k]).clamp(0., 1.);
            let beat = ((raw[k] / m.avg[k].max(1e-4) - 0.85) * 1.6).clamp(0., 1.);
            let target = 0.45 * level + 0.55 * beat;
            // quick to rise, slower to fall, like a VU meter
            let tau = if target > m.shown[k] { 0.035 } else { 0.16 };
            m.shown[k] += (target - m.shown[k]) * (1. - (-dt / tau).exp());
        }
        m.shown
    })
}

/// The "now playing" bars next to the current song: four bars that move
/// with the music (bass to treble, measured at the audio output) while it
/// plays, and rest when paused.
pub fn playing_bars(key: impl Into<String>, size: f32, color: Hsla, playing: bool) -> AnyElement {
    let bar_w = (size * 0.16).max(2.);
    let gap = (size * 0.1).max(1.);
    let bars = move |h: [f32; 4]| {
        div().size(px(size)).flex_none().flex().items_end().justify_center().gap(px(gap)).pb(px(size * 0.1)).children(
            // middle bars a touch taller: reads like the icon at rest
            [h[1], h[0], h[2], h[3]].into_iter().map(move |v| div().w(px(bar_w)).h(px(size * 0.8 * (0.16 + 0.84 * v))).rounded_full().bg(color)),
        )
    };
    if !playing {
        return bars([0.55, 0.3, 0.42, 0.22]).into_any_element();
    }
    use gpui::AnimationExt as _;
    div()
        .flex_none()
        .with_animation(
            ElementId::Name(format!("bars-{}", key.into()).into()),
            gpui::Animation::new(std::time::Duration::from_secs(1)).repeat(),
            move |el, _| el.child(bars(meter_levels())),
        )
        .into_any_element()
}
