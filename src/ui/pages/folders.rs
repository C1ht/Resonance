//! Folder browsing: the server's music folders as they are on disk, for
//! libraries whose tags don't tell the whole story. `Route::Folders` lists the
//! top-level folders; `Route::Folder(id)` shows a folder's subfolders, then
//! its songs.

use std::sync::Arc;

use gpui::{Context, ElementId, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Directory, Folder, Song};
use crate::state::{self, Loadable, Route, fetch};
use crate::theme::{Theme, theme};
use crate::ui::kit::{SmoothScroll, cover, failed, icon, loading, plural};
use crate::ui::pages::{Sticky, pad, page_scroll, page_title, play_buttons};
use crate::ui::tracks::{ListGeometry, Numbering, TrackOpts, track_list};

pub struct FoldersPage {
    /// None = the top level
    id: Option<String>,
    data: Loadable<Directory>,
    songs: Arc<Vec<Song>>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl FoldersPage {
    pub fn new(id: Option<String>, cx: &mut Context<Self>) -> Self {
        let key = id.clone();
        fetch(
            cx,
            move |c| match &key {
                Some(id) => c.directory(id),
                None => Ok(Directory { name: "Folders".into(), folders: c.folder_roots()?, ..Default::default() }),
            },
            |this: &mut Self, res, _| match res {
                Ok(d) => {
                    this.songs = Arc::new(d.songs.clone());
                    this.data = Loadable::Ready(d);
                }
                Err(e) => this.data = Loadable::Failed(e.to_string()),
            },
        );
        Self { id, data: Loadable::Loading, songs: Arc::new(vec![]), scroll: SmoothScroll::new(), geo: ListGeometry::default() }
    }
}

/// A folder row: its cover (or a folder icon) and name. r10 row, 6px in -> r4 art.
fn folder_row(i: usize, f: &Folder, t: &Theme, cx: &gpui::App) -> gpui::AnyElement {
    let id = f.id.clone();
    let hover = t.hover;
    div()
        .id(ElementId::Name(format!("folder-{i}").into()))
        .h(px(52.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| state::navigate(Route::Folder(id.clone()), cx))
        .child(div().size(px(40.)).flex_none().rounded(px(4.)).bg(t.panel_2).flex().items_center().justify_center().child(match &f.cover_art {
            Some(art) => cover(Some(art), 80, 4., cx).into_any_element(),
            None => icon("folder", 18., t.text_2).into_any_element(),
        }))
        .child(div().flex_1().min_w_0().truncate().text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).child(f.name.clone()))
        .child(icon("chevron-right", 15., t.text_3))
        .into_any_element()
}

impl Render for FoldersPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let (title, body) = match &self.data {
            Loadable::Loading => ("Folders".to_string(), loading(&t)),
            Loadable::Failed(e) => ("Folders".to_string(), failed(e, &t)),
            Loadable::Ready(d) => {
                let title = if self.id.is_none() || d.name.is_empty() { "Folders".to_string() } else { d.name.clone() };
                let mut col = div().flex().flex_col();
                // up one level (the top level has no parent; a folder whose parent is
                // a music folder root goes back to the list of top-level folders)
                if self.id.is_some() {
                    let parent = d.parent.clone();
                    let hover = t.hover;
                    col = col.child(
                        div()
                            .id("folder-up")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .mb(px(12.))
                            .px(px(10.))
                            .h(px(30.))
                            .rounded_full()
                            .self_start()
                            .cursor_pointer()
                            .text_size(px(13.5))
                            .text_color(t.text_2)
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                let parent = parent.clone();
                                // a parent that isn't browsable (a library root) falls back to the top level
                                state::spawn_app(
                                    cx,
                                    move |c| Ok(parent.filter(|p| c.directory(p).is_ok_and(|d| !d.name.is_empty()))),
                                    |p, cx| state::navigate(p.map(Route::Folder).unwrap_or(Route::Folders), cx),
                                );
                            })
                            .child(icon("chevron-left", 14., t.text_2))
                            .child("Up one folder"),
                    );
                }
                let meta = [
                    (!d.folders.is_empty()).then(|| plural(d.folders.len() as u32, "folder")),
                    (!d.songs.is_empty()).then(|| plural(d.songs.len() as u32, "song")),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                if !meta.is_empty() {
                    col = col.child(div().text_size(px(14.)).text_color(t.text_2).mb(px(14.)).child(meta));
                }
                if d.folders.is_empty() && d.songs.is_empty() {
                    col = col.child(div().pt(px(40.)).text_color(t.text_2).child("This folder is empty."));
                }
                if !self.songs.is_empty() {
                    col = col.child(div().mb(px(10.)).child(play_buttons("folder", self.songs.clone(), title.clone(), &t)));
                }
                col = col.children(d.folders.iter().enumerate().map(|(i, f)| folder_row(i, f, &t, cx)));
                if !self.songs.is_empty() {
                    col = col.child(div().mt(px(if d.folders.is_empty() { 0. } else { 20. })).child(track_list(
                        "folder-songs",
                        self.songs.clone(),
                        TrackOpts::new(true, true, Numbering::Index, Some(title.clone())),
                        &self.scroll,
                        &self.geo,
                        cx,
                    )));
                }
                (title, col.into_any_element())
            }
        };
        let sticky = Sticky::titled(&title);
        page_scroll(sticky, "folders-scroll", &self.scroll, div().px(px(pad())).pb(px(40.)).child(page_title(&title, &t)).child(body), cx)
    }
}
