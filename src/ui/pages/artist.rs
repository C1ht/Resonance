use std::sync::Arc;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Artist, ArtistInfo, Song};
use crate::player::PlayerEvent;
use crate::state::{self, Loadable, fetch};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, album_card, artist_card, card_row, card_width, cover, failed, loading, plural, section_head};
use crate::ui::pages::{Hero, Sticky, content_width, hero, pad, page_scroll, play_buttons_with};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

pub struct ArtistPage {
    artist: Loadable<Artist>,
    info: Option<ArtistInfo>,
    top: Arc<Vec<Song>>,
    scroll: SmoothScroll,
    geo: ListGeometry,
    /// discography expanded into a full grid
    all_albums: bool,
}

impl ArtistPage {
    pub fn new(id: String, cx: &mut Context<Self>) -> Self {
        let id2 = id.clone();
        fetch(
            cx,
            move |c| {
                let a = c.artist(&id)?;
                let top = c.top_songs(&a.name, 10).unwrap_or_default();
                Ok((a, top))
            },
            |this: &mut Self, res, _| match res {
                Ok((a, top)) => {
                    this.artist = Loadable::Ready(a);
                    this.top = Arc::new(top);
                }
                Err(e) => this.artist = Loadable::Failed(e.to_string()),
            },
        );
        fetch(cx, move |c| c.artist_info(&id2), |this: &mut Self, res, _| this.info = res.ok());
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        Self {
            artist: Loadable::Loading,
            info: None,
            top: Arc::new(Vec::new()),
            scroll: SmoothScroll::new(),
            geo: ListGeometry::default(),
            all_albums: false,
        }
    }
}

impl Render for ArtistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (cols, w) = card_width(content_width(window, cx), 168.);
        let body = match &self.artist {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready(a) => {
                let art_id = a.cover_art.clone().unwrap_or_else(|| a.id.clone());
                let mut parts: Vec<AnyElement> = vec![
                    hero(
                        Hero {
                            art: cover(Some(&art_id), 500, 999., cx),
                            round: true,
                            kicker: "Artist".into(),
                            title: a.name.clone(),
                            subtitle: None,
                            meta: plural(a.album.len() as u32, "album"),
                            extra: None,
                        },
                        window,
                        cx,
                    )
                    .into_any_element(),
                ];
                if !self.top.is_empty() {
                    let (aid, aname) = (a.id.clone(), a.name.clone());
                    let radio = crate::ui::kit::pill("artist-radio", Some("radio"), "Radio", false, &t, move |_, _, cx| {
                        let (id, name) = (aid.clone(), aname.clone());
                        crate::state::spawn_app(
                            cx,
                            move |c| c.artist_radio(&id, 60),
                            move |songs, cx| {
                                if songs.is_empty() {
                                    return crate::state::toast("No similar songs found", cx);
                                }
                                let label = format!("{name} radio");
                                crate::state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(label), false, cx));
                            },
                        );
                    })
                    .into_any_element();
                    parts.push(play_buttons_with("artist", self.top.clone(), format!("{} top songs", a.name), Some(radio), &t).into_any_element());
                    parts.push(
                        div()
                            .mb(px(34.))
                            .child(section_head("Popular", &t, None))
                            .child(track_list(
                                "artist-top",
                                self.top.clone(),
                                TrackOpts::new(true, true, Numbering::Index, Some(format!("{} top songs", a.name))),
                                &self.scroll,
                                &self.geo,
                                cx,
                            ))
                            .into_any_element(),
                    );
                }
                if !a.album.is_empty() {
                    let mut albums = a.album.clone();
                    albums.sort_by(|x, y| y.year.unwrap_or(0).cmp(&x.year.unwrap_or(0)));
                    let cards: Vec<AnyElement> = albums.iter().map(|al| album_card(al, w, cx)).collect();
                    let expanded = self.all_albums;
                    // only worth offering when the row doesn't already show everything
                    let toggle = (albums.len() > cols || expanded).then(|| {
                        let (hover_bg, hover_fg) = (t.hover, t.text);
                        div()
                            .id("disco-toggle")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(13.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_2)
                            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.all_albums = !this.all_albums;
                                cx.notify();
                            }))
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(if expanded { "Show less" } else { "Show all" })
                            .when(!expanded, |d| d.child(crate::ui::kit::icon_w("chevron-right", 15., t.text_2, gpui::FontWeight::SEMIBOLD)))
                            .into_any_element()
                    });
                    let body = if expanded {
                        div().flex().flex_wrap().gap(px(18.)).children(cards).into_any_element()
                    } else {
                        card_row("artist-albums", cards).into_any_element()
                    };
                    parts.push(div().mb(px(34.)).child(section_head("Discography", &t, toggle)).child(body).into_any_element());
                }
                if let Some(info) = &self.info {
                    if !info.similar_artist.is_empty() {
                        let cards = info.similar_artist.iter().map(|s| artist_card(s, w, cx)).collect();
                        parts.push(
                            div()
                                .mb(px(34.))
                                .child(section_head("Fans also like", &t, None))
                                .child(card_row("artist-similar", cards))
                                .into_any_element(),
                        );
                    }
                    if let Some(bio) = info.biography.as_deref().map(strip_html).filter(|b| !b.is_empty()) {
                        parts.push(
                            div()
                                .mb(px(34.))
                                .child(section_head("About", &t, None))
                                .child(div().max_w(px(760.)).text_size(px(14.5)).line_height(px(22.)).text_color(t.text_2).child(bio))
                                .into_any_element(),
                        );
                    }
                }
                div().children(parts).into_any_element()
            }
        };
        let sticky = match &self.artist {
            Loadable::Ready(a) => {
                let (cover, view) = (a.cover_art.clone().unwrap_or_else(|| a.id.clone()), cx.entity_id());
                Sticky::hero(a.name.clone()).with_play(self.top.clone(), format!("{} top songs", a.name)).with_cover(Some(&cover), view, cx)
            }
            _ => Sticky::hero(""),
        };
        page_scroll(sticky, "artist-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(body), cx)
    }
}

/// Last.fm bios come with a trailing "Read more on Last.fm" link.
fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'");
    out.split("Read more on Last.fm").next().unwrap_or("").trim().to_string()
}
