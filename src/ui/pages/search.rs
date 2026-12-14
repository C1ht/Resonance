//! Search results. The server finds candidates; `crate::search` ranks them. While
//! a new query is on its way, the previous results are filtered to it right away
//! (so typing narrows instantly instead of blanking), and recent queries are cached
//! so backspacing is instant too.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, Context, IntoElement, ParentElement, Pixels, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Playlist, Song};
use crate::player::PlayerEvent;
use crate::search::{self, Found, Ranked, Top, fold};
use crate::state::{self, Route};
use crate::theme::{Theme, theme};
use crate::ui::kit::{
    CardPlay, SmoothScroll, album_card, artist_card, card_play_fab, card_row, card_width, cover, failed, icon, loading, playlist_card, plural,
    section_head,
};
use crate::ui::pages::{Sticky, content_width, pad, page_scroll, page_title};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Songs,
    Artists,
    Albums,
    Playlists,
}

/// What the server returned for one query, plus the artist's most popular song ids
/// when the query is exactly an artist's name.
#[derive(Clone)]
struct Entry {
    found: Found,
    popular: Vec<String>,
}

/// The results on screen. `for_query` is the query they were ranked for: it lags
/// behind the typed query only while nothing better is available.
struct Shown {
    for_query: String,
    ranked: Ranked,
    songs: Arc<Vec<Song>>,
    top_songs: Arc<Vec<Song>>,
}

pub struct SearchPage {
    query: String,
    filter: Filter,
    cache: HashMap<String, Entry>,
    /// Cache keys, oldest first.
    order: Vec<String>,
    shown: Option<Shown>,
    error: Option<String>,
    /// Bumped per request, so a slow answer to an old query can't land on a new one.
    generation: u64,
    recent: Vec<String>,
    scroll: SmoothScroll,
    geo: ListGeometry,
    geo_top: ListGeometry,
}

const CACHED: usize = 24;
/// Songs beside the top result.
const TOP_SONGS: usize = 5;
/// Cards in each row of the All view.
const ROW: usize = 12;

thread_local! {
    /// The sidebar's playlists, kept here by the shell so search can match them by
    /// name without reading the shell (which may be mid-update when we're asked).
    static PLAYLISTS: RefCell<Vec<Playlist>> = const { RefCell::new(Vec::new()) };
}

pub fn set_playlists(v: &[Playlist]) {
    PLAYLISTS.with(|p| *p.borrow_mut() = v.to_vec());
}

fn playlists() -> Vec<Playlist> {
    PLAYLISTS.with(|p| p.borrow().clone())
}

impl SearchPage {
    pub fn new(query: String, cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        let mut p = Self {
            query: String::new(),
            filter: Filter::All,
            cache: HashMap::new(),
            order: Vec::new(),
            shown: None,
            error: None,
            generation: 0,
            recent: search::recent(),
            scroll: SmoothScroll::new(),
            geo: ListGeometry::default(),
            geo_top: ListGeometry::default(),
        };
        p.set_query(query, cx);
        p
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        let key = fold(&query);
        let same = fold(&self.query) == key;
        self.query = query;
        if same && (self.shown.is_some() || key.is_empty()) {
            return cx.notify();
        }
        self.error = None;
        self.generation += 1;
        if key.is_empty() {
            self.shown = None;
            self.recent = search::recent();
            self.filter = Filter::All;
            return cx.notify();
        }
        if let Some(e) = self.cache.get(&key).cloned() {
            self.show(&e);
        } else {
            self.instant(&key);
            self.request(key, cx);
        }
        cx.notify();
    }

    /// Filters the best cached results (the longest cached query this one extends,
    /// usually the one just before it) to the new query while the server answers.
    fn instant(&mut self, key: &str) {
        let base = self.cache.iter().filter(|(k, e)| key.starts_with(k.as_str()) && !e.found.fuzzy).max_by_key(|(k, _)| k.len()).map(|(_, e)| e);
        let Some(e) = base else { return };
        let ranked = search::rank(&self.query, &e.found.result, &playlists(), true, false);
        if !ranked.is_empty() {
            self.shown = Some(shown(self.query.clone(), ranked));
        }
    }

    fn request(&mut self, key: String, cx: &mut Context<Self>) {
        let generation = self.generation;
        let query = self.query.clone();
        state::fetch(
            cx,
            move |c| search::find(c, &query),
            move |this: &mut Self, res, cx| {
                if this.generation != generation {
                    return;
                }
                match res {
                    Ok(found) => {
                        let e = Entry { found, popular: vec![] };
                        this.store(key.clone(), e.clone());
                        this.show(&e);
                        this.fetch_popular(key, cx);
                    }
                    Err(err) => {
                        if this.shown.is_none() {
                            this.error = Some(err.to_string());
                        }
                    }
                }
            },
        );
    }

    /// When the query is exactly an artist's name, lifts their most popular songs:
    /// the server's search only returns a sample of an artist's songs, in no order.
    fn fetch_popular(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(Shown { ranked: Ranked { top: Some(Top::Artist(a)), .. }, .. }) = &self.shown else { return };
        if fold(&a.name) != key {
            return;
        }
        let name = a.name.clone();
        let generation = self.generation;
        state::fetch(
            cx,
            move |c| c.top_songs(&name, 10),
            move |this: &mut Self, res, _| {
                let Ok(top) = res else { return };
                let Some(mut e) = this.cache.get(&key).cloned().filter(|_| !top.is_empty()) else { return };
                e.popular = top.iter().map(|s| s.id.clone()).collect();
                let have: HashSet<String> = e.found.result.song.iter().map(|s| s.id.clone()).collect();
                e.found.result.song.extend(top.into_iter().filter(|s| !have.contains(&s.id)));
                this.store(key, e.clone());
                if this.generation == generation {
                    this.show(&e);
                }
            },
        );
    }

    fn store(&mut self, key: String, e: Entry) {
        self.order.retain(|k| *k != key);
        self.order.push(key.clone());
        self.cache.insert(key, e);
        while self.order.len() > CACHED {
            let old = self.order.remove(0);
            self.cache.remove(&old);
        }
    }

    fn show(&mut self, e: &Entry) {
        let f = &e.found;
        let ranked = search::rank_with(&self.query, &f.result, &playlists(), f.fuzzy, f.fuzzy, &e.popular);
        let new_query = self.shown.as_ref().is_none_or(|s| fold(&s.for_query) != fold(&self.query));
        self.shown = Some(shown(self.query.clone(), ranked));
        // a filter with nothing left in it falls back to All
        if !self.has(self.filter) {
            self.filter = Filter::All;
        }
        if new_query {
            self.scroll.reset();
        }
    }

    fn has(&self, f: Filter) -> bool {
        let Some(s) = &self.shown else { return f == Filter::All };
        let r = &s.ranked;
        match f {
            Filter::All => true,
            Filter::Songs => !r.songs.is_empty(),
            Filter::Artists => !r.artists.is_empty(),
            Filter::Albums => !r.albums.is_empty(),
            Filter::Playlists => !r.playlists.is_empty(),
        }
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if filter != self.filter {
            self.filter = filter;
            self.scroll.reset();
            cx.notify();
        }
    }
}

fn shown(for_query: String, ranked: Ranked) -> Shown {
    let songs = Arc::new(ranked.songs.clone());
    let top_songs = Arc::new(ranked.songs.iter().take(TOP_SONGS).cloned().collect());
    Shown { for_query, ranked, songs, top_songs }
}

/// Runs a search from inside the page (a recent search clicked), through the shell
/// so the search box shows it too.
fn run(q: String, cx: &mut App) {
    state::with_shell_pub(cx, move |shell, cx| shell.run_search(q, cx));
}

fn plays(songs: Vec<Song>, at: usize, label: String, cx: &mut App) {
    if songs.is_empty() {
        return state::toast("Nothing to play", cx);
    }
    state::player(cx).update(cx, |p, cx| p.play_songs(songs, at, Some(label), false, cx));
}

/// Small text button beside a section heading.
fn text_btn(id: impl Into<gpui::ElementId>, label: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let hover = t.hover;
    div()
        .id(id.into())
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(13.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text_2)
        .hover(move |s| s.bg(hover))
        .child(label)
}

impl SearchPage {
    fn chips(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let hover = t.hover;
        let r = self.shown.as_ref().map(|s| &s.ranked);
        let count = |f: Filter| -> Option<usize> {
            let r = r?;
            match f {
                Filter::All => None,
                Filter::Songs => Some(r.songs.len()),
                Filter::Artists => Some(r.artists.len()),
                Filter::Albums => Some(r.albums.len()),
                Filter::Playlists => Some(r.playlists.len()),
            }
        };
        let kinds = [
            (Filter::All, "All"),
            (Filter::Songs, "Songs"),
            (Filter::Artists, "Artists"),
            (Filter::Albums, "Albums"),
            (Filter::Playlists, "Playlists"),
        ];
        div().flex().flex_wrap().gap(px(8.)).children(kinds.into_iter().filter(|(f, _)| self.has(*f)).map(|(f, label)| {
            let on = self.filter == f;
            div()
                .id(("search-filter", f as usize))
                .px(px(14.))
                .h(px(32.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .cursor_pointer()
                .text_size(px(13.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when(on, |d| d.bg(t.primary_bg).text_color(t.primary_fg))
                .when(!on, |d| d.bg(t.secondary_bg).text_color(t.text).hover(move |s| s.bg(hover)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(f, cx)))
                .child(label)
                .children(count(f).map(|n| {
                    let c = if on { t.primary_fg.opacity(0.6) } else { t.text_3 };
                    div().text_color(c).font_weight(gpui::FontWeight::MEDIUM).child(if n > 99 { "99+".to_string() } else { n.to_string() })
                }))
        }))
    }

    /// No query yet: recent searches.
    fn start(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        if self.recent.is_empty() {
            return div()
                .text_color(t.text_2)
                .text_size(px(15.))
                .child("Find artists, albums, songs and playlists in your library.")
                .into_any_element();
        }
        let hover = t.hover;
        let clear = text_btn("recent-clear", "Clear", &t)
            .on_click(cx.listener(|this, _, _, cx| {
                search::forget_all();
                this.recent.clear();
                cx.notify();
            }))
            .into_any_element();
        let rows: Vec<AnyElement> = self
            .recent
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let (go, del) = (q.clone(), q.clone());
                div()
                    .id(("recent", i))
                    .group("recent")
                    .h(px(44.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, _, cx| run(go.clone(), cx))
                    .child(icon("clock", 16., t.text_3))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(15.)).text_color(t.text).child(q.clone()))
                    .child(
                        div()
                            .id(("recent-x", i))
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .invisible()
                            .group_hover("recent", |s| s.visible())
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                search::forget(&del);
                                this.recent.retain(|x| *x != del);
                                cx.notify();
                            }))
                            .child(icon("x", 14., t.text_2)),
                    )
                    .into_any_element()
            })
            .collect();
        div().max_w(px(560.)).child(section_head("Recent searches", &t, Some(clear))).child(div().flex().flex_col().children(rows)).into_any_element()
    }

    /// "Show all" beside a section heading: switches to that filter.
    fn show_all(&self, f: Filter, hidden: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        (hidden > 0).then(|| {
            text_btn(("show-all", f as usize), "Show all", &t).on_click(cx.listener(move |this, _, _, cx| this.set_filter(f, cx))).into_any_element()
        })
    }

    fn all(&self, s: &Shown, wide: bool, avail: Pixels, card_w: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let r = &s.ranked;
        let source = Some(format!("Search: {}", s.for_query.trim()));
        let beside = wide && r.top.is_some();
        let songs_block = (!r.songs.is_empty()).then(|| {
            div()
                .flex_1()
                .min_w_0()
                .child(section_head("Songs", &t, self.show_all(Filter::Songs, r.songs.len().saturating_sub(TOP_SONGS), cx)))
                .child(track_list(
                    "search-top",
                    s.top_songs.clone(),
                    // beside the top result there's no room for the album column
                    TrackOpts::new(!beside, true, Numbering::Index, source),
                    &self.scroll,
                    &self.geo_top,
                    cx,
                ))
        });
        let top_block = r.top.as_ref().map(|top| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .when(wide, |d| d.w(px((f32::from(avail) * 0.4).clamp(300., 440.))))
                .child(section_head("Top result", &t, None))
                .child(top_card(top, &s.songs, &s.for_query, &t, cx))
        });
        let mut out = div().child(div().flex().gap(px(28.)).mb(px(34.)).when(!wide, |d| d.flex_col()).children(top_block).children(songs_block));
        let rows: [(&str, Filter, Vec<AnyElement>, usize); 3] = [
            ("Artists", Filter::Artists, r.artists.iter().take(ROW).map(|a| artist_card(a, card_w, cx)).collect(), r.artists.len()),
            ("Albums", Filter::Albums, r.albums.iter().take(ROW).map(|a| album_card(a, card_w, cx)).collect(), r.albums.len()),
            ("Playlists", Filter::Playlists, r.playlists.iter().take(ROW).map(|p| playlist_card(p, card_w, cx)).collect(), r.playlists.len()),
        ];
        for (title, f, cards, n) in rows {
            if !cards.is_empty() {
                out = out.child(
                    div()
                        .mb(px(34.))
                        .child(section_head(title, &t, self.show_all(f, n.saturating_sub(ROW), cx)))
                        .child(card_row(format!("s-{title}"), cards)),
                );
            }
        }
        out.into_any_element()
    }
}

/// The big card for the best match: opens it, or plays it from the round button.
fn top_card(top: &Top, songs: &Arc<Vec<Song>>, query: &str, t: &Theme, cx: &App) -> AnyElement {
    let (art_id, round, name, kind, sub) = match top {
        Top::Artist(a) => {
            let sub = a.album_count.filter(|n| *n > 0).map(|n| plural(n, "album")).unwrap_or_default();
            (Some(a.cover_art.clone().unwrap_or_else(|| a.id.clone())), true, a.name.clone(), "Artist", sub)
        }
        Top::Album(a) => (a.cover_art.clone(), false, a.name.clone(), "Album", a.artist_name().to_string()),
        Top::Song(s) => (s.cover_art.clone(), false, s.title.clone(), "Song", s.artist_name().to_string()),
        Top::Playlist(p) => (p.cover_art.clone(), false, p.name.clone(), "Playlist", plural(p.song_count, "song")),
    };
    let q = query.trim().to_string();
    let play: CardPlay = {
        let (top, songs) = (top.clone(), songs.clone());
        Rc::new(move |cx: &mut App| {
            search::remember(&q);
            match &top {
                Top::Song(s) => {
                    // the song, then the rest of the results
                    let (list, at) = match songs.iter().position(|x| x.id == s.id) {
                        Some(i) => ((*songs).clone(), i),
                        None => (vec![s.clone()], 0),
                    };
                    plays(list, at, format!("Search: {q}"), cx);
                }
                Top::Artist(a) => {
                    let (n, label) = (a.name.clone(), format!("{} top songs", a.name));
                    state::spawn_app(cx, move |c| c.top_songs(&n, 20), move |v, cx| plays(v, 0, label, cx));
                }
                Top::Album(a) => {
                    let (id, label) = (a.id.clone(), a.name.clone());
                    state::spawn_app(cx, move |c| Ok(c.album(&id)?.song), move |v, cx| plays(v, 0, label, cx));
                }
                Top::Playlist(p) => {
                    let (id, label) = (p.id.clone(), p.name.clone());
                    state::spawn_app(cx, move |c| Ok(c.playlist(&id)?.entry), move |v, cx| plays(v, 0, label, cx));
                }
            }
        })
    };
    let open = {
        let (top, play) = (top.clone(), play.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| match &top {
            Top::Artist(a) => state::navigate(Route::Artist(a.id.clone()), cx),
            Top::Album(a) => state::navigate(Route::Album(a.id.clone()), cx),
            Top::Playlist(p) => state::navigate(Route::Playlist(p.id.clone()), cx),
            // a song has no page of its own: clicking it plays it
            Top::Song(_) => play(cx),
        }
    };
    let menu = {
        let top = top.clone();
        move |ev: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
            let items = match &top {
                Top::Artist(a) => crate::ui::menu::artist_items(a),
                Top::Album(a) => crate::ui::menu::album_items(a, cx),
                Top::Song(s) => crate::ui::menu::song_items(s, cx),
                Top::Playlist(p) => crate::ui::menu::playlist_items(p),
            };
            state::open_menu(ev.position, items, cx);
        }
    };
    let hover = t.hover;
    let radius = if round { 999. } else { 8. };
    div()
        .id("top-result")
        .group("card")
        .relative()
        .flex_1()
        .p(px(20.))
        .rounded(px(14.))
        .bg(t.panel)
        .border_1()
        .border_color(t.border)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(open)
        .on_mouse_down(gpui::MouseButton::Right, menu)
        .child(div().size(px(96.)).flex_none().child(cover(art_id.as_deref(), 300, radius, cx)))
        .child(div().mt(px(18.)).child(crate::ui::kit::title_link(
            "top-title",
            // a song's name opens its album; other kinds open from the card itself
            match top {
                Top::Song(s) => s.album_id.as_deref(),
                _ => None,
            },
            div().text_size(px(28.)).font_weight(gpui::FontWeight::EXTRA_BOLD).text_color(t.text).truncate().child(name),
        )))
        .child(
            div()
                .mt(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .pr(px(56.))
                .child(
                    div()
                        .flex_none()
                        .px(px(9.))
                        .py(px(3.))
                        .rounded_full()
                        .bg(t.secondary_bg)
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(kind),
                )
                .when(!sub.is_empty(), |d| d.child(div().min_w_0().truncate().text_size(px(14.)).text_color(t.text_2).child(sub))),
        )
        .child(card_play_fab("top-result-play".into(), 46., t, play))
        .into_any_element()
}

fn grid(cards: Vec<AnyElement>) -> AnyElement {
    div().flex().flex_wrap().gap(px(18.)).children(cards).into_any_element()
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let avail = content_width(window, cx);
        let (_, card_w) = card_width(avail, 160.);
        let wide = f32::from(avail) >= 820.;
        let q = self.query.trim().to_string();

        let body: AnyElement = if q.is_empty() {
            self.start(cx)
        } else if let Some(e) = &self.error {
            failed(e, &t)
        } else if let Some(s) = self.shown.take() {
            let r = &s.ranked;
            let el = if r.is_empty() {
                div()
                    .pt(px(40.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("search", 34., t.text_3))
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(19.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(t.text)
                            .child(format!("No results for “{q}”")),
                    )
                    .child(div().text_size(px(14.5)).text_color(t.text_2).child("Check the spelling, or try fewer words."))
                    .into_any_element()
            } else {
                match self.filter {
                    Filter::All => self.all(&s, wide, avail, card_w, cx),
                    Filter::Songs => track_list(
                        "search",
                        s.songs.clone(),
                        TrackOpts::new(true, true, Numbering::Index, Some(format!("Search: {}", s.for_query.trim()))),
                        &self.scroll,
                        &self.geo,
                        cx,
                    ),
                    Filter::Artists => grid(r.artists.iter().map(|a| artist_card(a, card_w, cx)).collect()),
                    Filter::Albums => grid(r.albums.iter().map(|a| album_card(a, card_w, cx)).collect()),
                    Filter::Playlists => grid(r.playlists.iter().map(|p| playlist_card(p, card_w, cx)).collect()),
                }
            };
            // still showing an earlier query's results: faded until the new ones land
            let stale = fold(&s.for_query) != fold(&self.query);
            let fuzzy = r.fuzzy && !r.is_empty() && !stale;
            self.shown = Some(s);
            div()
                .when(fuzzy, |d| {
                    d.child(
                        div()
                            .mb(px(20.))
                            .text_size(px(14.5))
                            .text_color(t.text_2)
                            .child(format!("Nothing matches “{q}” exactly. Showing similar spellings.")),
                    )
                })
                .child(div().when(stale, |d| d.opacity(0.45)).child(el))
                .into_any_element()
        } else {
            loading(&t)
        };

        let title = if q.is_empty() { "Search".to_string() } else { format!("“{q}”") };
        page_scroll(
            Sticky::titled(title),
            "search-scroll",
            &self.scroll,
            div()
                .px(px(pad()))
                .pb(px(40.))
                .when(q.is_empty(), |d| d.child(page_title("Search", &t)))
                .when(!q.is_empty(), |d| d.pt(px(18.)).child(div().mb(px(24.)).child(self.chips(cx))))
                .child(body),
            cx,
        )
    }
}
