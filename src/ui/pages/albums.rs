//! Album grids loaded a page at a time as you scroll: all albums (A–Z),
//! recently added, most played, or one genre.

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::Album;
use crate::state::fetch;
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, album_card, card_width, failed, loading};
use crate::ui::pages::{GridGeometry, Sticky, content_width, pad, page_scroll, page_title, virtual_grid};

const PAGE: u32 = 120;

/// Sort options for the main Albums page (as in the original app).
const SORTS: [(&str, &str); 9] = [
    ("newest", "Recently added"),
    ("alphabeticalByName", "Title"),
    ("alphabeticalByArtist", "Artist"),
    ("frequent", "Most played"),
    ("recent", "Recently played"),
    ("highest", "Top rated"),
    ("starred", "Favourites"),
    ("byYear", "Release year"),
    ("random", "Random"),
];

pub struct AlbumsPage {
    kind: &'static str,
    genre: Option<String>,
    title: String,
    albums: Vec<Album>,
    busy: bool,
    done: bool,
    error: Option<String>,
    scroll: SmoothScroll,
    geo: GridGeometry,
    /// The main Albums page offers sorting.
    sortable: bool,
}

impl AlbumsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut p = Self::of("newest", None, "Albums", cx);
        p.sortable = true;
        p
    }

    fn set_sort(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        self.kind = kind;
        self.albums.clear();
        self.done = false;
        self.busy = false;
        self.error = None;
        self.scroll.reset();
        self.more(cx);
        cx.notify();
    }

    /// `kind` is a getAlbumList2 type ("newest", "frequent", "byGenre"…).
    pub fn of(kind: &'static str, genre: Option<String>, title: &str, cx: &mut Context<Self>) -> Self {
        let mut p = Self {
            kind,
            genre,
            title: title.to_string(),
            albums: Vec::new(),
            busy: false,
            done: false,
            error: None,
            scroll: SmoothScroll::new(),
            geo: GridGeometry::default(),
            sortable: false,
        };
        p.more(cx);
        p
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.done {
            return;
        }
        self.busy = true;
        let offset = self.albums.len() as u32;
        let (kind, genre) = (self.kind, self.genre.clone());
        fetch(
            cx,
            move |c| match (genre, kind) {
                (Some(g), _) => c.album_list_genre(&g, PAGE, offset),
                (None, "byYear") => c.album_list_by_year(PAGE, offset),
                (None, k) => c.album_list(k, PAGE, offset),
            },
            move |this: &mut Self, res, _| {
                if this.kind != kind {
                    return; // the sort changed meanwhile
                }
                this.busy = false;
                match res {
                    Ok(list) => {
                        this.done = (list.len() as u32) < PAGE;
                        this.albums.extend(list);
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
            },
        );
    }
}

impl Render for AlbumsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        // keep loading while the end of the list is within a couple of screens
        let max = f32::from(self.scroll.handle.max_offset().y);
        if !self.done && !self.busy && -f32::from(self.scroll.handle.offset().y) > max - 1600. {
            self.more(cx);
        }
        let (cols, w) = card_width(content_width(window, cx), 168.);
        let body = if let Some(e) = &self.error {
            failed(e, &t)
        } else if self.albums.is_empty() {
            loading(&t)
        } else {
            let albums = &self.albums;
            virtual_grid(albums.len(), cols, f32::from(w) + 74., &self.scroll, &self.geo, |i| album_card(&albums[i], w, cx))
        };
        let sticky = Sticky::titled(self.title.clone());
        page_scroll(
            sticky,
            "albums-scroll",
            &self.scroll,
            div()
                .px(px(pad()))
                .pb(px(40.))
                .child({
                    let genre = self.genre.clone();
                    let sortable = self.sortable;
                    let kind = self.kind;
                    let label = SORTS.iter().find(|s| s.0 == kind).map(|s| s.1).unwrap_or("Sort");
                    let me = cx.entity().downgrade();
                    let me2 = me.clone();
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(page_title(&self.title, &t))
                        .when(sortable, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .gap(px(10.))
                                    .when(kind == "random", |d| {
                                        d.child(crate::ui::kit::pill("albums-reshuffle", Some("refresh"), "Reshuffle", false, &t, move |_, _, cx| {
                                            let _ = me2.update(cx, |p, cx| p.set_sort("random", cx));
                                        }))
                                    })
                                    .child(crate::ui::kit::pill("albums-sort", Some("up-down"), label, false, &t, |_, _, _| {}).on_mouse_down(
                                        gpui::MouseButton::Left,
                                        move |ev, _, cx| {
                                            cx.stop_propagation();
                                            let items = SORTS
                                                .iter()
                                                .map(|(k, l)| {
                                                    let me = me.clone();
                                                    let k: &'static str = k;
                                                    crate::ui::menu::MenuItem::new(if k == kind { "check" } else { "album" }, *l, move |_, cx| {
                                                        let _ = me.update(cx, |p, cx| p.set_sort(k, cx));
                                                    })
                                                })
                                                .collect();
                                            crate::state::open_menu(ev.position, items, cx);
                                        },
                                    )),
                            )
                        })
                        .when_some(genre, |d, g| {
                            d.child(crate::ui::kit::pill("genre-mix", Some("shuffle"), "Play mix", true, &t, move |_, _, cx| {
                                let g = g.clone();
                                crate::state::spawn_app(
                                    cx,
                                    move |c| c.random_songs_by(80, Some(&g), None).map(|s| (s, g)),
                                    |(songs, g), cx| {
                                        crate::state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(format!("{g} mix")), false, cx));
                                    },
                                );
                            }))
                        })
                })
                .child(body),
            cx,
        )
    }
}
