use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, IntoElement, MouseButton, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::api::{Playlist, Song};
use crate::player::PlayerEvent;
use crate::state::{self, AppState, Loadable, fetch};
use crate::theme::theme;
use crate::ui::dialogs::{self, BusEvent};
use crate::ui::kit::{SmoothScroll, cover, failed, fmt_long, icon_btn, loading, plural};
use crate::ui::menu::MenuItem;
use crate::ui::pages::{Hero, Sticky, hero, pad, page_scroll, play_buttons};
use crate::ui::playlist_adder::PlaylistAdder;
use crate::ui::tracks::{ListGeometry, Numbering, PlaylistEdit, TrackOpts, track_list};

pub struct PlaylistPage {
    id: String,
    data: Loadable<(Playlist, Arc<Vec<Song>>)>,
    adder: Option<Entity<PlaylistAdder>>,
    scroll: SmoothScroll,
    geo: ListGeometry,
}

impl PlaylistPage {
    pub fn new(id: String, cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify()).detach();
        let bus = cx.global::<AppState>().bus.clone();
        cx.subscribe(&bus, |this: &mut Self, _, ev: &BusEvent, cx| {
            if let BusEvent::PlaylistChanged(id) = ev
                && *id == this.id
            {
                this.reload(cx);
            }
        })
        .detach();
        let mut p = Self { id, data: Loadable::Loading, adder: None, scroll: SmoothScroll::new(), geo: ListGeometry::default() };
        p.reload(cx);
        p
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let id = self.id.clone();
        fetch(
            cx,
            move |c| {
                let mut p = c.playlist(&id)?;
                let songs = Arc::new(std::mem::take(&mut p.entry));
                Ok((p, songs))
            },
            |this: &mut Self, res, cx| match res {
                Ok((p, songs)) => {
                    if !p.readonly {
                        match &this.adder {
                            Some(a) => a.update(cx, |a, cx| a.set_songs(songs.clone(), cx)),
                            None => {
                                let (id, name, s) = (p.id.clone(), p.name.clone(), songs.clone());
                                this.adder = Some(cx.new(|cx| PlaylistAdder::new(id, name, s, cx)));
                            }
                        }
                    }
                    this.data = Loadable::Ready((p, songs));
                }
                Err(e) => this.data = Loadable::Failed(e.to_string()),
            },
        );
    }

    /// Applies an edit locally (instant) and returns the new list for saving.
    fn edit_songs(&mut self, f: impl FnOnce(&mut Vec<Song>), cx: &mut Context<Self>) -> Option<Vec<Song>> {
        let Loadable::Ready((p, songs)) = &mut self.data else { return None };
        let mut list = (**songs).clone();
        f(&mut list);
        *songs = Arc::new(list.clone());
        p.song_count = list.len() as u32;
        p.duration = list.iter().filter_map(|s| s.duration).sum();
        if let Some(a) = &self.adder {
            let s = songs.clone();
            a.update(cx, |a, cx| a.set_songs(s, cx));
        }
        cx.notify();
        Some(list)
    }

    fn reorder(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from + 1 == to {
            return;
        }
        let moved = |l: &mut Vec<Song>| {
            if from < l.len() {
                let s = l.remove(from);
                let to = if to > from { to - 1 } else { to };
                l.insert(to.min(l.len()), s);
            }
        };
        let Some(list) = self.edit_songs(moved, cx) else { return };
        let id = self.id.clone();
        let ids: Vec<String> = list.iter().map(|s| s.id.clone()).collect();
        fetch(
            cx,
            move |c| c.set_playlist_songs(&id, &ids),
            |this: &mut Self, res, cx| {
                if let Err(e) = res {
                    state::toast(format!("Couldn't save the new order: {e}"), cx);
                    this.reload(cx);
                }
            },
        );
    }

    fn remove(&mut self, indexes: Vec<usize>, cx: &mut Context<Self>) {
        let mut title = String::new();
        let n = indexes.len();
        let removed = |l: &mut Vec<Song>| {
            // highest first so earlier indexes stay valid
            let mut idx = indexes.clone();
            idx.sort_unstable_by(|a, b| b.cmp(a));
            for i in idx {
                if i < l.len() {
                    title = l.remove(i).title;
                }
            }
        };
        // the list as it was, for Undo
        let before: Vec<Song> = match &self.data {
            Loadable::Ready((_, songs)) => (**songs).clone(),
            _ => return,
        };
        if self.edit_songs(removed, cx).is_none() {
            return;
        }
        let id = self.id.clone();
        let me = cx.entity().downgrade();
        fetch(
            cx,
            move |c| c.remove_from_playlist(&id, &indexes),
            move |this: &mut Self, res, cx| match res {
                Ok(()) => {
                    state::refresh_playlists(cx);
                    let msg = if n == 1 { format!("Removed “{title}”") } else { format!("Removed {n} songs") };
                    let pid = this.id.clone();
                    state::toast_undo(
                        msg,
                        move |cx| {
                            // put the whole list back in its old order
                            let (pid, before, me) = (pid.clone(), before.clone(), me.clone());
                            let ids: Vec<String> = before.iter().map(|s| s.id.clone()).collect();
                            let _ = me.update(cx, |this, cx| {
                                this.edit_songs(|l| *l = before.clone(), cx);
                            });
                            state::spawn_app(
                                cx,
                                move |c| c.set_playlist_songs(&pid, &ids),
                                move |_, cx| {
                                    state::refresh_playlists(cx);
                                    let _ = me.update(cx, |this, cx| this.reload(cx));
                                },
                            );
                        },
                        cx,
                    );
                }
                Err(e) => {
                    state::toast(format!("Couldn't remove the song: {e}"), cx);
                    this.reload(cx);
                }
            },
        );
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let body = match &self.data {
            Loadable::Loading => loading(&t),
            Loadable::Failed(e) => failed(e, &t),
            Loadable::Ready((p, songs)) => {
                let mut meta = Vec::new();
                if let Some(o) = &p.owner {
                    meta.push(o.clone());
                }
                meta.push(format!("{}, {}", plural(p.song_count, "song"), fmt_long(p.duration)));
                if p.readonly {
                    meta.push("smart playlist".into());
                }
                let subtitle = p
                    .comment
                    .clone()
                    .filter(|c| !c.is_empty())
                    .map(|c| div().text_size(px(15.)).text_color(t.text_2).line_clamp(2).child(c).into_any_element());
                let editable = !p.readonly;
                let (pid, pname) = (p.id.clone(), p.name.clone());
                let more = icon_btn("pl-more", "more", 20., t.text_2, &t, |_, _, _| {}).on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                    let (a, b) = (pid.clone(), pname.clone());
                    let (c, d) = (pid.clone(), pname.clone());
                    let items = vec![
                        MenuItem::new("edit", "Rename", move |window, cx| dialogs::rename_playlist(a.clone(), b.clone(), window, cx)),
                        MenuItem::new("trash", "Delete playlist", move |_, cx| dialogs::delete_playlist(c.clone(), d.clone(), cx)),
                    ];
                    state::open_menu(ev.position, items, cx);
                    cx.stop_propagation();
                });
                let mut opts = TrackOpts::new(true, true, Numbering::Index, Some(p.name.clone()));
                if editable {
                    let me = cx.entity().downgrade();
                    let me2 = me.clone();
                    opts.edit = Some(PlaylistEdit {
                        reorder: Rc::new(move |from, to, cx| {
                            let _ = me.update(cx, |this, cx| this.reorder(from, to, cx));
                        }),
                        remove: Rc::new(move |idx, cx| {
                            let _ = me2.update(cx, |this, cx| this.remove(idx, cx));
                        }),
                    });
                }
                div()
                    .child(hero(
                        Hero {
                            art: cover(p.cover_art.as_deref(), 500, 10., cx),
                            round: false,
                            kicker: "Playlist".into(),
                            title: p.name.clone(),
                            subtitle,
                            meta: meta.join(" · "),
                            extra: None,
                        },
                        window,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .when(!songs.is_empty(), |d| d.child(play_buttons("playlist", songs.clone(), p.name.clone(), &t)))
                            .when(editable, |d| d.child(more)),
                    )
                    .when(!songs.is_empty(), |d| d.child(track_list("playlist", songs.clone(), opts, &self.scroll, &self.geo, cx)))
                    .when(songs.is_empty() && !editable, |d| d.child(div().text_color(t.text_2).child("This playlist is empty.")))
                    .when_some(self.adder.clone().filter(|_| editable), |d, a| d.child(a))
                    .into_any_element()
            }
        };
        let sticky = match &self.data {
            Loadable::Ready((p, songs)) => {
                let (cover, view) = (p.cover_art.clone(), cx.entity_id());
                Sticky::hero(p.name.clone()).with_play(songs.clone(), p.name.clone()).with_cover(cover.as_deref(), view, cx)
            }
            _ => Sticky::hero(""),
        };
        page_scroll(sticky, "playlist-scroll", &self.scroll, div().px(px(pad())).pb(px(60.)).child(body), cx)
    }
}
