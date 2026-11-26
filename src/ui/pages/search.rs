use std::sync::Arc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Album, Artist, Song};
use crate::player::PlayerEvent;
use crate::state::{self, Loadable, fetch};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, album_card, artist_card, card_row, card_width, failed, loading, section_head};
use crate::ui::pages::{Sticky, content_width, pad, page_scroll, page_title};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

/// Which kind of result to show.
#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Songs,
    Albums,
    Artists,
}

pub struct SearchPage {
    query: String,
    filter: Filter,
    data: Loadable<(Vec<Artist>, Vec<Album>, Arc<Vec<Song>>)>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl SearchPage {
    pub fn new(query: String, cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        let mut p =
            Self { query: String::new(), filter: Filter::All, data: Loadable::Loading, scroll: SmoothScroll::new(), geo: ListGeometry::default() };
        p.set_query(query, cx);
        p
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.query {
            return;
        }
        self.query = query;
        self.load(cx);
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if filter != self.filter {
            self.filter = filter;
            self.load(cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let query = self.query.clone();
        if query.trim().is_empty() {
            self.data = Loadable::Ready((vec![], vec![], Arc::new(vec![])));
            return cx.notify();
        }
        // a filtered search fetches many more of its one kind
        let (ar, al, so) = match self.filter {
            Filter::All => (12, 18, 40),
            Filter::Songs => (0, 0, 300),
            Filter::Albums => (0, 150, 0),
            Filter::Artists => (150, 0, 0),
        };
        self.data = Loadable::Loading;
        cx.notify();
        fetch(
            cx,
            move |c| c.search_counts(&query, ar, al, so),
            |this: &mut Self, res, _| {
                this.data = match res {
                    Ok(r) => Loadable::Ready((r.artist, r.album, Arc::new(r.song))),
                    Err(e) => Loadable::Failed(e.to_string()),
                };
                this.scroll.reset();
            },
        );
    }
}

impl Render for SearchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (_, w) = card_width(content_width(window, cx), 160.);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready((artists, albums, songs)) if self.filter == Filter::Albums || self.filter == Filter::Artists => {
                // one kind: every result as a wrapping grid of cards
                let cards: Vec<gpui::AnyElement> = if self.filter == Filter::Albums {
                    albums.iter().map(|a| album_card(a, w, cx)).collect()
                } else {
                    artists.iter().map(|a| artist_card(a, w, cx)).collect()
                };
                if cards.is_empty() {
                    div().text_color(t.text_2).child(format!("No results for “{}”", self.query)).into_any_element()
                } else {
                    div().flex().flex_wrap().gap(px(18.)).children(cards).into_any_element()
                }
            }
            Loadable::Ready((artists, albums, songs)) => {
                let empty = artists.is_empty() && albums.is_empty() && songs.is_empty();
                div()
                    .when(!songs.is_empty(), |d| {
                        d.child(div().mb(px(34.)).child(section_head("Songs", &t, None)).child(track_list(
                            "search",
                            songs.clone(),
                            TrackOpts::new(true, true, Numbering::Index, Some(format!("Search: {}", self.query))),
                            &self.scroll,
                            &self.geo,
                            cx,
                        )))
                    })
                    .when(!artists.is_empty(), |d| {
                        d.child(
                            div()
                                .mb(px(34.))
                                .child(section_head("Artists", &t, None))
                                .child(card_row("s-artists", artists.iter().map(|a| artist_card(a, w, cx)).collect())),
                        )
                    })
                    .when(!albums.is_empty(), |d| {
                        d.child(
                            div()
                                .mb(px(34.))
                                .child(section_head("Albums", &t, None))
                                .child(card_row("s-albums", albums.iter().map(|a| album_card(a, w, cx)).collect())),
                        )
                    })
                    .when(empty && !self.query.trim().is_empty(), |d| d.text_color(t.text_2).child(format!("No results for “{}”", self.query)))
                    .when(self.query.trim().is_empty(), |d| d.text_color(t.text_2).child("Search your whole library: artists, albums and songs."))
                    .into_any_element()
            }
        };
        let title = if self.query.trim().is_empty() { "Search".to_string() } else { format!("Results for “{}”", self.query.trim()) };
        let sticky = Sticky::titled(title.clone());
        let hover = t.hover;
        let chips = div().flex().flex_wrap().gap(px(8.)).mt(px(-8.)).mb(px(24.)).children(
            [(Filter::All, "All"), (Filter::Songs, "Songs"), (Filter::Albums, "Albums"), (Filter::Artists, "Artists")].into_iter().enumerate().map(
                |(i, (f, label))| {
                    let on = self.filter == f;
                    div()
                        .id(("search-filter", i))
                        .px(px(14.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .cursor_pointer()
                        .text_size(px(13.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .when(on, |d| d.bg(t.primary_bg).text_color(t.primary_fg))
                        .when(!on, |d| d.bg(t.secondary_bg).text_color(t.text).hover(move |s| s.bg(hover)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_filter(f, cx)))
                        .child(label)
                },
            ),
        );
        page_scroll(
            sticky,
            "search-scroll",
            &self.scroll,
            div().px(px(pad())).pb(px(40.)).child(page_title(&title, &t)).when(!self.query.trim().is_empty(), |d| d.child(chips)).child(body),
            cx,
        )
    }
}
