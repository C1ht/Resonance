//! The compact player: a small window with the cover, title, artist,
//! previous / play / next and a progress line. Opened from the ⋯ menu, the
//! tray or Ctrl+M; the expand button (or the cover) brings back the main window.

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px, relative};

use crate::player::Player;
use crate::state;
use crate::theme::theme;
use crate::ui::kit::{cover, icon, icon_btn, swap_icon};

pub struct MiniWindow;

impl MiniWindow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        MiniWindow
    }
}

impl Render for MiniWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p: &Player = state::player(cx).read(cx);
        let song = p.current().cloned().filter(|_| p.radio.is_none());
        let radio = p.radio.clone();
        let (playing, pos, dur) = (p.playing, p.live_position(), p.duration);
        let frac = if dur > 0. { (pos / dur).clamp(0., 1.) as f32 } else { 0. };
        let vh = f32::from(window.viewport_size().height);
        // the cover fills the height (minus 12px padding each side)
        let art = (vh - 24.).clamp(56., 140.);
        let (title, artist) = match (&song, &radio) {
            (Some(s), _) => (s.title.clone(), s.artist.clone().unwrap_or_default()),
            (None, Some(r)) => (r.name.clone(), "Live radio".into()),
            _ => ("Nothing playing".into(), String::new()),
        };
        let btn = |id: &'static str, name: &'static str, f: fn(&mut Player, &mut Context<Player>)| {
            icon_btn(id, name, 17., t.text, &t, move |_, _, cx| state::player(cx).update(cx, |p, cx| f(p, cx)))
        };
        let (pbg, pfg) = (t.primary_bg, t.primary_fg);
        if playing {
            window.request_animation_frame(); // smooth progress line
        }
        div()
            .size_full()
            .font(crate::ui::kit::app_font())
            .relative()
            .bg(t.panel)
            .text_color(t.text)
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(12.))
            .child(
                div()
                    .id("mini-cover")
                    .size(px(art))
                    .flex_none()
                    .rounded(px(8.))
                    .bg(t.panel_2)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(|_, _, cx| crate::windows::show_main(cx))
                    .child(match &song {
                        Some(s) => cover(s.cover_art.as_deref(), 200, 8., cx).into_any_element(),
                        None => icon(if radio.is_some() { "radio" } else { "music" }, 24., t.text_3).into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(title))
                                    .child(div().text_size(px(12.5)).text_color(t.text_2).truncate().child(artist)),
                            )
                            .child(icon_btn("mini-expand", "expand", 14., t.text_2, &t, |_, _, cx| crate::windows::show_main(cx)).size(px(26.))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(radio.is_none(), |d| d.child(btn("miniw-prev", "prev", Player::prev)))
                            .child(
                                div()
                                    .id("miniw-play")
                                    .size(px(34.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(pbg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(|_, _, cx| state::player(cx).update(cx, |p, cx| p.toggle(cx)))
                                    .child(swap_icon("miniw-play", if playing { "pause" } else { "play" }, 16., pfg)),
                            )
                            .when(radio.is_none(), |d| d.child(btn("miniw-next", "next", Player::next))),
                    ),
            )
            .when(radio.is_none(), |d| {
                d.child(div().absolute().left_0().right_0().bottom_0().h(px(3.)).bg(t.track).child(div().h_full().w(relative(frac)).bg(t.accent)))
            })
    }
}
