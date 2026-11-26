//! Songs downloaded for offline playback.

use std::sync::Arc;

use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::offline;
use crate::player::PlayerEvent;
use crate::state;
use crate::theme::theme;
use crate::ui::dialogs::ConfirmDialog;
use crate::ui::kit::{SmoothScroll, icon, pill, plural};
use crate::ui::pages::{Sticky, pad, page_scroll, page_title, play_buttons};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

pub struct DownloadedPage {
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl DownloadedPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        Self { scroll: SmoothScroll::new(), geo: ListGeometry::default() }
    }
}

impl Render for DownloadedPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (songs, size) = offline::list();
        let songs = Arc::new(songs);
        let body = if songs.is_empty() {
            div()
                .pt(px(60.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .child(icon("download", 40., t.text_3))
                .child(div().text_size(px(19.)).font_weight(gpui::FontWeight::BOLD).child("Nothing downloaded yet"))
                .child(
                    div()
                        .text_color(t.text_2)
                        .text_size(px(14.))
                        .child("Use “Download for offline” on songs, albums and playlists to listen without a connection."),
                )
                .into_any_element()
        } else {
            let ids: Vec<String> = songs.iter().map(|s| s.id.clone()).collect();
            div()
                .child(div().text_color(t.text_2).text_size(px(14.)).mb(px(16.)).child(format!(
                    "{} · {}",
                    plural(songs.len() as u32, "song"),
                    offline::fmt_bytes(size)
                )))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.))
                        .child(play_buttons("downloaded", songs.clone(), "Downloaded".into(), &t))
                        .child(pill("dl-folder", Some("folder"), "Open folder", false, &t, |_, _, cx| cx.open_with_system(&offline::folder())))
                        .child(pill("dl-clear", Some("trash"), "Remove all", false, &t, move |_, _, cx| {
                            let ids = ids.clone();
                            ConfirmDialog::open(
                                "Remove all downloads?",
                                "Every downloaded song will be deleted from this computer. They stay on your server.",
                                "Remove all",
                                move |cx| {
                                    offline::remove(&ids);
                                    cx.refresh_windows();
                                },
                                cx,
                            );
                        })),
                )
                .child(track_list(
                    "downloaded",
                    songs.clone(),
                    TrackOpts::new(true, true, Numbering::Index, Some("Downloaded".into())),
                    &self.scroll,
                    &self.geo,
                    cx,
                ))
                .into_any_element()
        };
        let sticky = Sticky::titled("Downloaded");
        page_scroll(sticky, "downloaded-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(page_title("Downloaded", &t)).child(body), cx)
    }
}
