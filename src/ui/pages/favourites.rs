use std::sync::Arc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::api::{Album, Song};
use crate::player::PlayerEvent;
use crate::state::{self, Loadable, fetch};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, album_card, card_row, card_width, failed, loading, section_head};
use crate::ui::pages::{Sticky, content_width, pad, page_scroll, page_title, play_buttons};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

pub struct FavouritesPage {
    data: Loadable<(Vec<Album>, Arc<Vec<Song>>)>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl FavouritesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        fetch(
            cx,
            |c| c.starred(),
            |this: &mut Self, res, _| {
                this.data = match res {
                    Ok(r) => Loadable::Ready((r.album, Arc::new(r.song))),
                    Err(e) => Loadable::Failed(e.to_string()),
                }
            },
        );
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        Self { data: Loadable::Loading, scroll: SmoothScroll::new(), geo: ListGeometry::default() }
    }
}

impl Render for FavouritesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (_, w) = card_width(content_width(window, cx), 168.);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready((albums, songs)) => div()
                .when(!albums.is_empty(), |d| {
                    d.child(
                        div()
                            .mb(px(34.))
                            .child(section_head("Albums", &t, None))
                            .child(card_row("fav-albums", albums.iter().map(|a| album_card(a, w, cx)).collect())),
                    )
                })
                .when(!songs.is_empty(), |d| {
                    d.child(section_head("Songs", &t, None)).child(play_buttons("fav", songs.clone(), "Favourites".into(), &t)).child(track_list(
                        "fav",
                        songs.clone(),
                        TrackOpts::new(true, true, Numbering::Index, Some("Favourites".into())),
                        &self.scroll,
                        &self.geo,
                        cx,
                    ))
                })
                .when(albums.is_empty() && songs.is_empty(), |d| d.text_color(t.text_2).child("Nothing starred yet."))
                .into_any_element(),
        };
        let sticky = match &self.data {
            Loadable::Ready((_, songs)) => Sticky::titled("Favourites").with_play(songs.clone(), "Favourites".into()),
            _ => Sticky::titled("Favourites"),
        };
        page_scroll(sticky, "fav-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(page_title("Favourites", &t)).child(body), cx)
    }
}

use gpui::prelude::FluentBuilder as _;
