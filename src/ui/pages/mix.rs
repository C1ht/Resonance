use std::sync::Arc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::api::Song;
use crate::player::PlayerEvent;
use crate::recommend::{self, Mix};
use crate::state;
use crate::theme::theme;
use crate::ui::home_widgets::mix_cover;
use crate::ui::kit::{SmoothScroll, failed, fmt_long, plural};
use crate::ui::pages::{Hero, Sticky, hero, pad, page_scroll, play_buttons};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

pub struct MixPage {
    mix: Option<(Mix, Arc<Vec<Song>>)>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl MixPage {
    pub fn new(id: String, cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        // mixes are cached on disk for the day by the Home page
        let mix = recommend::cached_mix(&id).map(|m| {
            let songs = Arc::new(m.songs.clone());
            (m, songs)
        });
        Self { mix, scroll: SmoothScroll::new(), geo: ListGeometry::default() }
    }
}

impl Render for MixPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let body = match &self.mix {
            None => failed("This mix has been replaced by today's mixes. Go back to Home.", &t),
            Some((m, songs)) => {
                let total: u32 = songs.iter().filter_map(|s| s.duration).sum();
                div()
                    .child(hero(
                        Hero {
                            art: mix_cover(m, px(212.), 10., cx),
                            round: false,
                            kicker: "Made for you".into(),
                            title: m.title.clone(),
                            subtitle: Some(div().text_size(px(15.)).text_color(t.text_2).line_clamp(2).child(m.subtitle.clone()).into_any_element()),
                            meta: format!("{}, {}", plural(songs.len() as u32, "song"), fmt_long(total)),
                            extra: None,
                        },
                        window,
                        cx,
                    ))
                    .child(play_buttons("mix", songs.clone(), m.title.clone(), &t))
                    .child(track_list(
                        "mix",
                        songs.clone(),
                        TrackOpts::new(true, true, Numbering::Index, Some(m.title.clone())),
                        &self.scroll,
                        &self.geo,
                        cx,
                    ))
                    .into_any_element()
            }
        };
        let sticky = match &self.mix {
            Some((m, songs)) => Sticky::hero(m.title.clone()).with_play(songs.clone(), m.title.clone()),
            None => Sticky::hero(""),
        };
        page_scroll(sticky, "mix-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(body), cx)
    }
}
