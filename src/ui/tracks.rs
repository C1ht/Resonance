//! The track table used by album, playlist, artist, search and favourites
//! pages. Rows are virtualised: only those near the viewport are built, so a
//! 5,000-song playlist scrolls as smoothly as a 10-song album.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, AppContext as _, Bounds, ElementId, IntoElement, ParentElement, Pixels, Styled, canvas, div, prelude::*, px};

use crate::api::Song;
use crate::state::{self, Route};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, cover, fmt_time, icon};

const ROW_H: f32 = 54.;
const OVERSCAN: f32 = 700.;
/// Height of a "Disc 2" heading between the discs of an album.
const DISC_H: f32 = 44.;

#[derive(Clone, Copy, PartialEq)]
pub enum Numbering {
    Track,
    Index,
}

#[derive(Clone)]
pub struct TrackOpts {
    pub show_album: bool,
    pub show_cover: bool,
    pub numbering: Numbering,
    /// "Playing from …" label for the queue.
    pub source: Option<String>,
    /// Editable playlist: rows can be dragged to reorder and removed from the menu.
    pub edit: Option<PlaylistEdit>,
    /// Albums: a heading before each disc when there's more than one.
    pub disc_headers: bool,
    /// Clicking a song's title opens its album (off on the album page itself).
    pub title_links: bool,
}

impl TrackOpts {
    pub fn new(show_album: bool, show_cover: bool, numbering: Numbering, source: Option<String>) -> Self {
        Self { show_album, show_cover, numbering, source, edit: None, disc_headers: false, title_links: true }
    }
}

#[derive(Clone)]
pub struct PlaylistEdit {
    /// (from, to): move the song at `from` so it lands before the row at `to`.
    pub reorder: Rc<dyn Fn(usize, usize, &mut App)>,
    /// Removes the songs at these playlist indexes.
    pub remove: Rc<dyn Fn(Vec<usize>, &mut App)>,
}

/// What's carried while a row is dragged.
#[derive(Clone)]
pub struct DraggedRow {
    pub ix: usize,
    pub title: String,
}

struct DragPreview(String);

impl gpui::Render for DragPreview {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px(px(14.))
            .py(px(8.))
            .rounded(px(9.))
            .bg(t.menu_bg)
            .border_1()
            .border_color(t.border_hi)
            .shadow_lg()
            .text_size(px(14.))
            .child(self.0.clone())
    }
}

/// Where the list starts inside its scroll container, measured each frame.
#[derive(Clone, Default)]
pub struct ListGeometry(Rc<Cell<f32>>, Rc<std::cell::RefCell<Selection>>);

/// Selected rows (shift/ctrl-click), kept with the list's geometry.
#[derive(Default)]
pub struct Selection {
    pub rows: std::collections::BTreeSet<usize>,
    anchor: Option<usize>,
}

/// The track list the user last clicked in: keyboard selection acts on it.
struct ActiveList {
    sel: Rc<std::cell::RefCell<Selection>>,
    songs: Arc<Vec<Song>>,
    source: Option<String>,
}

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<ActiveList>> = const { std::cell::RefCell::new(None) };
}

fn set_active(sel: &Rc<std::cell::RefCell<Selection>>, songs: &Arc<Vec<Song>>, source: &Option<String>) {
    ACTIVE.with(|a| *a.borrow_mut() = Some(ActiveList { sel: sel.clone(), songs: songs.clone(), source: source.clone() }));
}

/// Forget the active list (e.g. after navigating away).
pub fn clear_active() {
    ACTIVE.with(|a| *a.borrow_mut() = None);
}

/// Keyboard selection in the active list: Ctrl+A selects all, Enter plays the
/// selection, ↑/↓ move it, Esc clears it. Returns true when the key was used.
pub fn handle_key(key: &str, ctrl: bool, cx: &mut App) -> bool {
    let Some((sel, songs, source)) = ACTIVE.with(|a| a.borrow().as_ref().map(|l| (l.sel.clone(), l.songs.clone(), l.source.clone()))) else {
        return false;
    };
    let mut s = sel.borrow_mut();
    match (key, ctrl) {
        ("a", true) => {
            s.rows = (0..songs.len()).collect();
            s.anchor = Some(0);
        }
        ("escape", false) if !s.rows.is_empty() => s.rows.clear(),
        ("enter", false) if !s.rows.is_empty() => {
            let rows: Vec<usize> = s.rows.iter().copied().collect();
            drop(s);
            let player = state::player(cx);
            if rows.len() == 1 {
                let list = (*songs).clone();
                player.update(cx, |p, cx| p.play_songs(list, rows[0], source, false, cx));
            } else {
                let picked: Vec<Song> = rows.iter().filter_map(|&k| songs.get(k).cloned()).collect();
                player.update(cx, |p, cx| p.play_songs(picked, 0, source, false, cx));
            }
            return true;
        }
        ("down", false) | ("up", false) if !s.rows.is_empty() && !songs.is_empty() => {
            let cur = if key == "down" { *s.rows.last().unwrap() } else { *s.rows.first().unwrap() };
            let n = if key == "down" { (cur + 1).min(songs.len() - 1) } else { cur.saturating_sub(1) };
            s.rows = [n].into_iter().collect();
            s.anchor = Some(n);
        }
        _ => return false,
    }
    drop(s);
    cx.refresh_windows();
    true
}

/// Double-click plays from that row.
fn ev_double(ev: &gpui::ClickEvent, i: usize, list: &Arc<Vec<Song>>, source: &Option<String>, cx: &mut App) {
    if ev.click_count() >= 2 {
        let songs = (**list).clone();
        let source = source.clone();
        state::player(cx).update(cx, |p, cx| p.play_songs(songs, i, source, false, cx));
    }
}

pub fn track_list(id: &str, songs: Arc<Vec<Song>>, opts: TrackOpts, scroll: &SmoothScroll, geo: &ListGeometry, cx: &App) -> AnyElement {
    let t = theme(cx);
    let n = songs.len();
    // disc headings: (first row of the disc, disc number), only for multi-disc albums
    let mut discs: Vec<(usize, u32)> = Vec::new();
    if opts.disc_headers {
        for (i, s) in songs.iter().enumerate() {
            let d = s.disc_number.unwrap_or(1);
            if discs.last().is_none_or(|(_, last)| *last != d) {
                discs.push((i, d));
            }
        }
        if discs.len() < 2 {
            discs.clear();
        }
    }
    // a row's top: rows above it plus the headings before (and of) its disc
    let row_top = |i: usize| i as f32 * ROW_H + discs.iter().filter(|(start, _)| *start <= i).count() as f32 * DISC_H;
    let total_h = n as f32 * ROW_H + discs.len() as f32 * DISC_H;

    // visible range from the scroll position (one frame behind for the list's
    // own offset, covered by the overscan)
    let view_h = f32::from(scroll.handle.bounds().size.height).max(800.);
    let scrolled = -f32::from(scroll.handle.offset().y);
    let top = scrolled - geo.0.get();
    let (first, last) = if discs.is_empty() {
        let first = ((top - OVERSCAN) / ROW_H).floor().max(0.) as usize;
        (first, (((top + view_h + OVERSCAN) / ROW_H).ceil().max(0.) as usize).min(n))
    } else {
        let first = (0..n).find(|&i| row_top(i) + ROW_H >= top - OVERSCAN).unwrap_or(n);
        (first, (first..n).find(|&i| row_top(i) > top + view_h + OVERSCAN).unwrap_or(n))
    };

    let player = state::player(cx);
    let p = player.read(cx);
    let cur_id = p.current().map(|s| s.id.clone());
    let playing = p.playing;

    let geo_cell = geo.0.clone();
    let handle = scroll.handle.clone();
    let measure = canvas(
        move |bounds: Bounds<Pixels>, _, _| {
            // content-relative y of the list = window y - container y - scroll offset
            let container = handle.bounds();
            let y = f32::from(bounds.origin.y) - f32::from(container.origin.y) - f32::from(handle.offset().y);
            geo_cell.set(y);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size(px(1.));

    let header = div()
        .flex()
        .items_center()
        .h(px(36.))
        .px(px(12.))
        .gap(px(14.))
        .border_b_1()
        .border_color(t.line)
        .text_size(px(12.5))
        .text_color(t.text_3)
        .child(div().w(px(28.)).text_right().child("#"))
        .when(opts.show_cover, |d| d.child(div().w(px(40.))))
        .child(div().flex_1().child("Title"))
        .when(opts.show_album, |d| d.child(div().flex_1().child("Album")))
        .child(div().w(px(34.)))
        .child(div().w(px(56.)).text_right().child("Time"))
        .child(div().w(px(28.)));

    let mut rows = Vec::with_capacity(last.saturating_sub(first));
    for i in first..last {
        let s = &songs[i];
        let is_cur = cur_id.as_deref() == Some(s.id.as_str());
        let selected = geo.1.borrow().rows.contains(&i);
        let num = match opts.numbering {
            Numbering::Track => s.track.unwrap_or(i as u32 + 1),
            Numbering::Index => i as u32 + 1,
        };
        let list = songs.clone();
        let source = opts.source.clone();
        let (play_list, play_source) = (list.clone(), source.clone());
        let hover = t.hover;
        let album_id = s.album_id.clone();
        let title_album = s.album_id.clone().filter(|_| opts.title_links);
        let title_color = if is_cur { t.accent } else { t.text };
        let starred = state::starred(&s.id, &s.starred, cx);
        let star_id = s.id.clone();
        let menu_song = s.clone();
        let row = div()
            .id(ElementId::Name(format!("{id}-row-{i}").into()))
            .group("row")
            .absolute()
            .left_0()
            .right_0()
            .top(px(row_top(i)))
            .h(px(ROW_H))
            .flex()
            .items_center()
            .px(px(12.))
            .gap(px(14.))
            .rounded(px(12.))
            .hover(move |s| s.bg(hover))
            .when(is_cur, |d| d.bg(t.active))
            .when(selected, |d| d.bg(t.accent_soft))
            .on_mouse_down(gpui::MouseButton::Right, {
                let edit = opts.edit.clone();
                let sel = geo.1.clone();
                let all = songs.clone();
                move |ev, window, cx| {
                    set_active(&sel, &all, &None);
                    // right-click outside the selection selects just this row
                    let rows: Vec<usize> = {
                        let mut s = sel.borrow_mut();
                        if !s.rows.contains(&i) {
                            s.rows = [i].into_iter().collect();
                            s.anchor = Some(i);
                        }
                        s.rows.iter().copied().collect()
                    };
                    window.refresh();
                    let mut items = if rows.len() > 1 {
                        crate::ui::menu::songs_items(rows.iter().filter_map(|&k| all.get(k).cloned()).collect(), cx)
                    } else {
                        crate::ui::menu::song_items(&menu_song, cx)
                    };
                    if let Some(e) = &edit {
                        let remove = e.remove.clone();
                        let label = if rows.len() > 1 {
                            format!("Remove {} songs from this playlist", rows.len())
                        } else {
                            "Remove from this playlist".into()
                        };
                        items.push(crate::ui::menu::MenuItem::Separator);
                        items.push(crate::ui::menu::MenuItem::new("trash", label, move |_, cx| remove(rows.clone(), cx)));
                    }
                    state::open_menu(ev.position, items, cx);
                }
            })
            .on_click({
                let sel = geo.1.clone();
                let all = songs.clone();
                move |ev, window, cx| {
                    set_active(&sel, &all, &source);
                    if let gpui::ClickEvent::Mouse(m) = ev {
                        let mods = m.down.modifiers;
                        let mut s = sel.borrow_mut();
                        if mods.shift {
                            let a = s.anchor.unwrap_or(i);
                            if !(mods.control || mods.platform) {
                                s.rows.clear();
                            }
                            s.rows.extend(a.min(i)..=a.max(i));
                        } else if mods.control || mods.platform {
                            if !s.rows.remove(&i) {
                                s.rows.insert(i);
                            }
                            s.anchor = Some(i);
                        } else {
                            s.rows = [i].into_iter().collect();
                            s.anchor = Some(i);
                        }
                        drop(s);
                        window.refresh();
                    }
                    ev_double(ev, i, &list, &source, cx);
                }
            })
            // number (or the playing bars); on hover a play/pause button you can
            // single-click, so playing doesn't depend on discovering double-click
            .child({
                let (list, source) = (play_list, play_source);
                div()
                    .id(ElementId::Name(format!("{id}-play-{i}").into()))
                    .relative()
                    .w(px(28.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_size(px(14.))
                    .text_color(if is_cur { t.accent } else { t.text_2 })
                    .cursor_pointer()
                    .child(div().group_hover("row", |s| s.invisible()).child(if is_cur && playing {
                        crate::ui::kit::playing_bars(format!("{id}-{i}"), 15., t.accent, true)
                    } else {
                        div().child(num.to_string()).into_any_element()
                    }))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(-1.))
                            .flex()
                            .items_center()
                            .invisible()
                            .group_hover("row", |s| s.visible())
                            // blurred crossfade between play and pause, like the player bar
                            .child(crate::ui::kit::swap_icon(
                                &format!("{id}-pp-{}", s.id),
                                if is_cur && playing { "pause" } else { "play" },
                                15.,
                                if is_cur { t.accent } else { t.text },
                            )),
                    )
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if is_cur {
                            state::player(cx).update(cx, |p, cx| p.toggle(cx));
                        } else {
                            let songs = (*list).clone();
                            let src = source.clone();
                            state::player(cx).update(cx, |p, cx| p.play_songs(songs, i, src, false, cx));
                        }
                    })
            })
            .when(opts.show_cover, |d| {
                d.child(div().size(px(40.)).flex_none().rounded(px(5.)).overflow_hidden().child(cover(s.cover_art.as_deref(), 80, 5., cx)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .id(ElementId::Name(format!("{id}-ti-{i}").into()))
                                    .min_w_0()
                                    .text_size(px(14.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(title_color)
                                    .truncate()
                                    .when_some(title_album, |d, a| {
                                        d.cursor_pointer().hover(|s| s.underline()).on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            state::navigate(Route::Album(a.clone()), cx);
                                        })
                                    })
                                    .child(s.title.clone()),
                            )
                            .when(crate::offline::is_downloaded(&s.id), |d| d.child(icon("downloaded", 13., t.accent)))
                            .when_some(crate::offline::progress(&s.id), |d, p| {
                                d.child(div().text_size(px(11.5)).text_color(t.text_3).child(format!("{}%", (p * 100.) as u32)))
                            }),
                    )
                    .child(crate::ui::kit::artist_links(&format!("{id}-ar-{i}"), s, 13., t.text_2)),
            )
            .when(opts.show_album, |d| {
                d.child(
                    // a flex row so the link is only as wide as its text
                    div().flex_1().min_w_0().flex().items_center().child(
                        div()
                            .id(ElementId::Name(format!("{id}-al-{i}").into()))
                            .min_w_0()
                            .text_size(px(13.5))
                            .text_color(t.text_2)
                            .truncate()
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .on_click(move |_, _, cx| {
                                if let Some(a) = &album_id {
                                    state::navigate(Route::Album(a.clone()), cx);
                                }
                            })
                            .child(s.album.clone().unwrap_or_default()),
                    ),
                )
            })
            .child(
                div()
                    .id(ElementId::Name(format!("{id}-heart-{i}").into()))
                    .w(px(34.))
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .when(!starred, |d| d.invisible().group_hover("row", |s| s.visible()))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        state::set_starred(star_id.clone(), !starred, cx);
                    })
                    .child(crate::ui::kit::swap_icon(
                        &format!("{id}-heart-{}", s.id),
                        if starred { "heart-fill" } else { "heart" },
                        16.,
                        if starred { t.accent } else { t.text_2 },
                    )),
            )
            .child(div().w(px(56.)).text_right().text_size(px(13.5)).text_color(t.text_2).child(fmt_time(s.dur())))
            // the song menu without needing to know about right-click
            .child({
                let song = s.clone();
                let edit = opts.edit.clone();
                div()
                    .id(ElementId::Name(format!("{id}-more-{i}").into()))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .invisible()
                    .group_hover("row", |s| s.visible())
                    .hover(move |s| s.bg(t.hover))
                    .child(icon("more", 16., t.text_2))
                    .on_mouse_down(gpui::MouseButton::Left, move |ev, _, cx| {
                        cx.stop_propagation();
                        let mut items = crate::ui::menu::song_items(&song, cx);
                        if let Some(e) = &edit {
                            let remove = e.remove.clone();
                            items.push(crate::ui::menu::MenuItem::Separator);
                            items.push(crate::ui::menu::MenuItem::new("trash", "Remove from this playlist", move |_, cx| remove(vec![i], cx)));
                        }
                        state::open_menu(ev.position, items, cx);
                    })
            });
        let row = match &opts.edit {
            Some(e) => {
                let reorder = e.reorder.clone();
                let accent = t.accent;
                row.on_drag(DraggedRow { ix: i, title: s.title.clone() }, |d, _, _, cx| cx.new(|_| DragPreview(d.title.clone())))
                    .drag_over::<DraggedRow>(move |st, _, _, _| st.border_t_2().border_color(accent))
                    .on_drop(move |d: &DraggedRow, _, cx| reorder(d.ix, i, cx))
            }
            None => row,
        };
        rows.push(row.into_any_element());
    }

    div()
        .flex()
        .flex_col()
        .w_full()
        .child(header)
        .child(div().relative().w_full().h(px(total_h)).mt(px(6.)).child(measure).children(rows).children(discs.iter().map(|&(start, d)| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(row_top(start) - DISC_H))
                .h(px(DISC_H))
                .flex()
                .items_end()
                .gap(px(10.))
                .px(px(12.))
                .pb(px(8.))
                .text_size(px(13.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.text_2)
                .child(div().w(px(28.)).flex().justify_end().child(crate::ui::kit::icon("album", 16., t.text_3)))
                .child(format!("Disc {d}"))
        })))
        .into_any_element()
}
