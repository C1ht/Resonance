use std::sync::Arc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Album, Song};
use crate::player::PlayerEvent;
use crate::state::{self, Loadable, load_into};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, cover, failed, fmt_long, loading, plural};
use crate::ui::pages::{Hero, Sticky, hero, pad, page_scroll, play_buttons};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

pub struct AlbumPage {
    data: Loadable<(Album, Arc<Vec<Song>>)>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl AlbumPage {
    pub fn new(id: String, cx: &mut Context<Self>) -> Self {
        load_into(
            cx,
            move |c| {
                let mut a = c.album(&id)?;
                let songs = Arc::new(std::mem::take(&mut a.song));
                Ok((a, songs))
            },
            |v: &mut Self| &mut v.data,
        );
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        Self { data: Loadable::Loading, scroll: SmoothScroll::new(), geo: ListGeometry::default() }
    }
}

impl Render for AlbumPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready((a, songs)) => {
                let total: u32 = songs.iter().filter_map(|s| s.duration).sum();
                let mut meta = Vec::new();
                if let Some(g) = &a.genre {
                    meta.push(g.clone());
                }
                if let Some(y) = a.year.filter(|y| *y > 0) {
                    meta.push(y.to_string());
                }
                meta.push(format!("{}, {}", plural(songs.len() as u32, "song"), fmt_long(total)));
                // each credited artist is its own link
                let subtitle = crate::ui::kit::album_artist_links("hero-artist", a, 20., t.text);
                div()
                    .child(hero(
                        Hero {
                            art: cover(a.cover_art.as_deref(), 500, 10., cx),
                            round: false,
                            kicker: "Album".into(),
                            title: a.name.clone(),
                            subtitle: Some(subtitle),
                            meta: meta.join(" · "),
                            extra: Some(crate::ui::quality::badge("album-quality", crate::ui::quality::songs_badge(songs), true, cx)),
                        },
                        window,
                        cx,
                    ))
                    .child({
                        // album actions (queue, playlist, download, go to artist…) without a right-click
                        let album = a.clone();
                        div().flex().items_start().gap(px(4.)).child(play_buttons("album", songs.clone(), a.name.clone(), &t)).child(
                            crate::ui::kit::icon_btn("pl-more", "more", 20., t.text_2, &t, |_, _, _| {}).on_mouse_down(
                                gpui::MouseButton::Left,
                                move |ev, _, cx| {
                                    cx.stop_propagation();
                                    let items = crate::ui::menu::album_items(&album, cx);
                                    state::open_menu(ev.position, items, cx);
                                },
                            ),
                        )
                    })
                    .child(track_list(
                        "album",
                        songs.clone(),
                        {
                            let mut o = TrackOpts::new(false, false, Numbering::Track, Some(a.name.clone()));
                            o.disc_headers = true;
                            o.title_links = false;
                            o
                        },
                        &self.scroll,
                        &self.geo,
                        cx,
                    ))
                    .into_any_element()
            }
        };
        let sticky = match &self.data {
            Loadable::Ready((a, songs)) => {
                let (cover, view) = (a.cover_art.clone(), cx.entity_id());
                Sticky::hero(a.name.clone()).with_play(songs.clone(), a.name.clone()).with_cover(cover.as_deref(), view, cx)
            }
            _ => Sticky::hero(""),
        };
        page_scroll(sticky, "album-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(body), cx)
    }
}
