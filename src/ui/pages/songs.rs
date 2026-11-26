//! Every song in the library, loaded a page at a time as you scroll.

use std::sync::Arc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::api::Song;
use crate::player::PlayerEvent;
use crate::state::{self, fetch};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, failed, loading, pill};
use crate::ui::pages::{Sticky, pad, page_scroll, page_title};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

const PAGE: u32 = 300;

pub struct SongsPage {
    songs: Arc<Vec<Song>>,
    busy: bool,
    done: bool,
    error: Option<String>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl SongsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        let mut p =
            Self { songs: Arc::new(vec![]), busy: false, done: false, error: None, scroll: SmoothScroll::new(), geo: ListGeometry::default() };
        p.more(cx);
        p
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.done {
            return;
        }
        self.busy = true;
        let offset = self.songs.len() as u32;
        fetch(
            cx,
            move |c| c.all_songs(offset, PAGE),
            |this: &mut Self, res, _| {
                this.busy = false;
                match res {
                    Ok(list) => {
                        this.done = (list.len() as u32) < PAGE;
                        let mut all = (*this.songs).clone();
                        all.extend(list);
                        this.songs = Arc::new(all);
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
            },
        );
    }
}

impl Render for SongsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let max = f32::from(self.scroll.handle.max_offset().y);
        if !self.done && !self.busy && -f32::from(self.scroll.handle.offset().y) > max - 2400. {
            self.more(cx);
        }
        let body = if let Some(e) = &self.error {
            failed(e, &t)
        } else if self.songs.is_empty() && !self.done {
            loading(&t)
        } else if self.songs.is_empty() {
            div().text_color(t.text_2).child("No songs found.").into_any_element()
        } else {
            track_list("songs", self.songs.clone(), TrackOpts::new(true, true, Numbering::Index, Some("Songs".into())), &self.scroll, &self.geo, cx)
        };
        let shuffle = pill("songs-shuffle", Some("shuffle"), "Shuffle all", true, &t, |_, _, cx| {
            state::spawn_app(
                cx,
                |c| c.random_songs(300),
                |songs, cx| {
                    state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some("All songs".into()), false, cx));
                },
            );
        });
        let sticky = Sticky::titled("Songs");
        page_scroll(
            sticky,
            "songs-scroll",
            &self.scroll,
            div()
                .px(px(pad()))
                .pb(px(40.))
                .child(div().flex().items_center().justify_between().child(page_title("Songs", &t)).child(shuffle))
                .child(body),
            cx,
        )
    }
}
