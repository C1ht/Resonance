use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::api::Artist;
use crate::state::{Loadable, load_into};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, artist_card, card_width, failed, loading};
use crate::ui::pages::{GridGeometry, Sticky, content_width, pad, page_scroll, page_title, virtual_grid};

pub struct ArtistsPage {
    data: Loadable<Vec<Artist>>,
    scroll: SmoothScroll,
    geo: GridGeometry,
}

impl ArtistsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        load_into(cx, |c| c.artists(), |v: &mut Self| &mut v.data);
        Self { data: Loadable::Loading, scroll: SmoothScroll::new(), geo: GridGeometry::default() }
    }
}

impl Render for ArtistsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (cols, w) = card_width(content_width(window, cx), 160.);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready(list) => virtual_grid(list.len(), cols, f32::from(w) + 70., &self.scroll, &self.geo, |i| artist_card(&list[i], w, cx)),
        };
        let sticky = Sticky::titled("Artists");
        page_scroll(sticky, "artists-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(page_title("Artists", &t)).child(body), cx)
    }
}
