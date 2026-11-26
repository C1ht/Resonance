use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::api::Playlist;
use crate::state::{Loadable, load_into};
use crate::theme::theme;
use crate::ui::kit::{SmoothScroll, card_width, failed, loading, playlist_card};
use crate::ui::pages::{GridGeometry, Sticky, content_width, pad, page_scroll, page_title, virtual_grid};

pub struct PlaylistsPage {
    data: Loadable<Vec<Playlist>>,
    scroll: SmoothScroll,
    geo: GridGeometry,
}

impl PlaylistsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        load_into(cx, |c| c.playlists(), |v: &mut Self| &mut v.data);
        Self { data: Loadable::Loading, scroll: SmoothScroll::new(), geo: GridGeometry::default() }
    }
}

impl Render for PlaylistsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (cols, w) = card_width(content_width(window, cx), 168.);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready(list) if list.is_empty() => div().text_color(t.text_2).child("No playlists yet.").into_any_element(),
            Loadable::Ready(list) => virtual_grid(list.len(), cols, f32::from(w) + 74., &self.scroll, &self.geo, |i| playlist_card(&list[i], w, cx)),
        };
        let sticky = Sticky::titled("Playlists");
        page_scroll(
            sticky,
            "playlists-scroll",
            &self.scroll,
            div()
                .px(px(pad()))
                .pb(px(40.))
                .child(div().flex().items_center().justify_between().child(page_title("Playlists", &t)).child(crate::ui::kit::pill(
                    "pls-new",
                    Some("plus"),
                    "New playlist",
                    false,
                    &t,
                    |_, window, cx| crate::ui::dialogs::new_playlist(vec![], window, cx),
                )))
                .child(body),
            cx,
        )
    }
}
