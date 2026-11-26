//! All genres as coloured tiles, biggest first.

use gpui::{Context, ElementId, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::Genre;
use crate::state::{self, Loadable, Route, load_into};
use crate::theme::theme;
use crate::ui::home_widgets::genre_colour;
use crate::ui::kit::{SmoothScroll, failed, loading};
use crate::ui::pages::{GridGeometry, Sticky, content_width, pad, page_scroll, page_title, virtual_grid};

pub struct GenresPage {
    data: Loadable<Vec<Genre>>,
    scroll: SmoothScroll,
    geo: GridGeometry,
}

impl GenresPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        load_into(
            cx,
            |c| {
                let mut g = c.genres()?;
                g.retain(|x| x.song_count > 0);
                g.sort_by(|a, b| b.song_count.cmp(&a.song_count));
                Ok(g)
            },
            |v: &mut Self| &mut v.data,
        );
        Self { data: Loadable::Loading, scroll: SmoothScroll::new(), geo: GridGeometry::default() }
    }
}

impl Render for GenresPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let cw = f32::from(content_width(window, cx));
        let cols = ((cw + 18.) / (220. + 18.)).floor().max(1.) as usize;
        let w = px(((cw - 18. * (cols as f32 - 1.)) / cols as f32).floor() - 1.);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready(list) => virtual_grid(list.len(), cols, 118., &self.scroll, &self.geo, |i| {
                let g = &list[i];
                let name = g.value.clone();
                div()
                    .id(ElementId::Name(format!("genre-{i}").into()))
                    .w(w)
                    .h(px(100.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(genre_colour(&g.value, t.dark))
                    .text_color(gpui::white())
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .on_click(move |_, _, cx| state::navigate(Route::Genre(name.clone()), cx))
                    .child(div().text_size(px(19.)).font_weight(gpui::FontWeight::EXTRA_BOLD).truncate().child(g.value.clone()))
                    .child(div().text_size(px(13.)).opacity(0.85).child(format!("{} albums · {} songs", g.album_count, g.song_count)))
                    .into_any_element()
            }),
        };
        let sticky = Sticky::titled("Genres");
        page_scroll(sticky, "genres-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(page_title("Genres", &t)).child(body), cx)
    }
}
