//! Right-click menus for songs, albums, artists and queue entries.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, ParentElement, Pixels, Point, Styled, Window, div, prelude::*, px};

use crate::api::{Album, Artist, Playlist, Song};
use crate::state::{self, Route};
use crate::theme::Theme;

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

pub enum MenuItem {
    Action { icon: &'static str, label: String, action: Action, danger: bool },
    Separator,
}

impl MenuItem {
    pub fn new(icon: &'static str, label: impl Into<String>, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        MenuItem::Action { icon, label: label.into(), action: Rc::new(action), danger: false }
    }
}

pub struct MenuState {
    pub at: Point<Pixels>,
    pub items: Vec<MenuItem>,
}

// ---------------------------------------------------------------------------
// Builders
// ---------------------------------------------------------------------------

pub fn song_items(song: &Song, cx: &App) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let s = song.clone();
    items.push(MenuItem::new("play", "Play", move |_, cx| {
        let s = s.clone();
        state::player(cx).update(cx, |p, cx| p.play_songs(vec![s], 0, None, false, cx));
    }));
    let s = song.clone();
    items.push(MenuItem::new("queue", "Play next", move |_, cx| {
        let s = s.clone();
        state::player(cx).update(cx, |p, cx| p.play_next(vec![s], cx));
    }));
    let s = song.clone();
    items.push(MenuItem::new("list", "Add to queue", move |_, cx| {
        let s = s.clone();
        state::player(cx).update(cx, |p, cx| p.add_to_queue(vec![s], cx));
    }));
    let s = song.clone();
    items.push(MenuItem::new("plus", "Add to playlist…", move |window, cx| crate::ui::dialogs::PlaylistPicker::open(vec![s.clone()], window, cx)));
    let s = song.clone();
    if crate::offline::is_downloaded(&song.id) {
        items.push(MenuItem::new("downloaded", "Remove download", move |_, cx| {
            crate::offline::remove(std::slice::from_ref(&s.id));
            cx.refresh_windows();
        }));
    } else {
        items.push(MenuItem::new("download", "Download for offline", move |_, cx| state::download_songs(vec![s.clone()], cx)));
    }
    items.push(MenuItem::Separator);
    let starred = state::starred(&song.id, &song.starred, cx);
    let id = song.id.clone();
    items.push(MenuItem::new(
        if starred { "heart-fill" } else { "heart" },
        if starred { "Remove from favourites" } else { "Add to favourites" },
        move |_, cx| state::set_starred(id.clone(), !starred, cx),
    ));
    items.push(MenuItem::Separator);
    let s = song.clone();
    items.push(MenuItem::new("radio", "Start radio", move |_, cx| state::start_radio(s.clone(), cx)));
    if let Some(a) = song.album_id.clone() {
        items.push(MenuItem::new("album", "Go to album", move |_, cx| state::navigate(Route::Album(a.clone()), cx)));
    }
    if let Some(a) = song.artist_id.clone() {
        items.push(MenuItem::new("mic", "Go to artist", move |_, cx| state::navigate(Route::Artist(a.clone()), cx)));
    }
    let s = song.clone();
    items.push(MenuItem::new("info", "Song info", move |_, cx| crate::ui::dialogs::SongInfo::open(s.clone(), cx)));
    items
}

/// Menu for several selected songs.
pub fn songs_items(songs: Vec<Song>, cx: &App) -> Vec<MenuItem> {
    let n = songs.len();
    let mut items = Vec::new();
    let s = songs.clone();
    items.push(MenuItem::new("play", format!("Play {n} songs"), move |_, cx| {
        let s = s.clone();
        state::player(cx).update(cx, |p, cx| p.play_songs(s, 0, None, false, cx));
    }));
    let s = songs.clone();
    items.push(MenuItem::new("queue", "Play next", move |_, cx| {
        let s = s.clone();
        state::player(cx).update(cx, |p, cx| p.play_next(s, cx));
    }));
    let s = songs.clone();
    items.push(MenuItem::new("list", "Add to queue", move |_, cx| {
        let s = s.clone();
        state::player(cx).update(cx, |p, cx| p.add_to_queue(s, cx));
    }));
    let s = songs.clone();
    items.push(MenuItem::new("plus", "Add to playlist…", move |window, cx| crate::ui::dialogs::PlaylistPicker::open(s.clone(), window, cx)));
    let s = songs.clone();
    if songs.iter().all(|x| crate::offline::is_downloaded(&x.id)) {
        items.push(MenuItem::new("downloaded", "Remove downloads", move |_, cx| {
            let ids: Vec<String> = s.iter().map(|x| x.id.clone()).collect();
            crate::offline::remove(&ids);
            cx.refresh_windows();
        }));
    } else {
        items.push(MenuItem::new("download", "Download for offline", move |_, cx| state::download_songs(s.clone(), cx)));
    }
    items.push(MenuItem::Separator);
    let all_starred = songs.iter().all(|x| state::starred(&x.id, &x.starred, cx));
    let ids: Vec<String> = songs.iter().map(|x| x.id.clone()).collect();
    items.push(MenuItem::new(
        if all_starred { "heart-fill" } else { "heart" },
        if all_starred { "Remove from favourites" } else { "Add to favourites" },
        move |_, cx| {
            for id in &ids {
                state::set_starred(id.clone(), !all_starred, cx);
            }
        },
    ));
    items
}

/// Album actions need the album's songs: fetched on demand.
fn with_album_songs(id: String, cx: &mut App, f: impl FnOnce(Vec<Song>, String, &mut App) + 'static) {
    state::spawn_app(cx, move |c| c.album(&id), move |a, cx| f(a.song, a.name, cx));
}

pub fn album_items(album: &Album, cx: &App) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let id = album.id.clone();
    items.push(MenuItem::new("play", "Play", move |_, cx| {
        with_album_songs(id.clone(), cx, |songs, name, cx| state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(name), false, cx)))
    }));
    let id = album.id.clone();
    items.push(MenuItem::new("shuffle", "Shuffle", move |_, cx| {
        with_album_songs(id.clone(), cx, |songs, name, cx| state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(name), true, cx)))
    }));
    let id = album.id.clone();
    items.push(MenuItem::new("queue", "Play next", move |_, cx| {
        with_album_songs(id.clone(), cx, |songs, _, cx| state::player(cx).update(cx, |p, cx| p.play_next(songs, cx)))
    }));
    let id = album.id.clone();
    items.push(MenuItem::new("list", "Add to queue", move |_, cx| {
        with_album_songs(id.clone(), cx, |songs, _, cx| state::player(cx).update(cx, |p, cx| p.add_to_queue(songs, cx)))
    }));
    let id = album.id.clone();
    items.push(MenuItem::new("plus", "Add to playlist…", move |window, cx| {
        let window_handle = window.window_handle();
        with_album_songs(id.clone(), cx, move |songs, _, cx| {
            let _ = window_handle.update(cx, |_, window, cx| crate::ui::dialogs::PlaylistPicker::open(songs, window, cx));
        })
    }));
    let id = album.id.clone();
    items.push(MenuItem::new("download", "Download for offline", move |_, cx| {
        with_album_songs(id.clone(), cx, |songs, _, cx| state::download_songs(songs, cx))
    }));
    items.push(MenuItem::Separator);
    let starred = state::starred(&album.id, &album.starred, cx);
    let id = album.id.clone();
    items.push(MenuItem::new(
        if starred { "heart-fill" } else { "heart" },
        if starred { "Remove from favourites" } else { "Add to favourites" },
        move |_, cx| state::set_starred(id.clone(), !starred, cx),
    ));
    if let Some(a) = album.artist_id.clone() {
        items.push(MenuItem::Separator);
        items.push(MenuItem::new("mic", "Go to artist", move |_, cx| state::navigate(Route::Artist(a.clone()), cx)));
    }
    items
}

/// Artist actions (artist cards): top songs, radio, everything shuffled.
pub fn artist_items(artist: &Artist) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let name = artist.name.clone();
    items.push(MenuItem::new("play", "Play top songs", move |_, cx| {
        let (n, label) = (name.clone(), format!("{name} top songs"));
        state::spawn_app(
            cx,
            move |c| c.top_songs(&n, 20),
            move |songs, cx| {
                if songs.is_empty() {
                    return state::toast("No top songs found", cx);
                }
                state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(label), false, cx))
            },
        );
    }));
    let (id, name) = (artist.id.clone(), artist.name.clone());
    items.push(MenuItem::new("radio", "Start artist radio", move |_, cx| {
        let (id, name) = (id.clone(), name.clone());
        state::spawn_app(
            cx,
            move |c| c.artist_radio(&id, 60),
            move |songs, cx| {
                if songs.is_empty() {
                    return state::toast("No similar songs found", cx);
                }
                state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(format!("{name} radio")), false, cx))
            },
        );
    }));
    let (id, name) = (artist.id.clone(), artist.name.clone());
    items.push(MenuItem::new("shuffle", "Shuffle all", move |_, cx| {
        let (id, name) = (id.clone(), name.clone());
        state::spawn_app(
            cx,
            move |c| {
                // every song on every album
                let a = c.artist(&id)?;
                let mut songs = Vec::new();
                for al in a.album {
                    songs.extend(c.album(&al.id)?.song);
                }
                Ok(songs)
            },
            move |songs, cx| {
                if songs.is_empty() {
                    return state::toast("No songs found", cx);
                }
                state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(name), true, cx))
            },
        );
    }));
    items.push(MenuItem::Separator);
    let id = artist.id.clone();
    items.push(MenuItem::new("mic", "Go to artist", move |_, cx| state::navigate(Route::Artist(id.clone()), cx)));
    items
}

/// Playlist actions need the playlist's songs: fetched on demand.
fn with_playlist_songs(id: String, cx: &mut App, f: impl FnOnce(Vec<Song>, String, &mut App) + 'static) {
    state::spawn_app(cx, move |c| c.playlist(&id), move |p, cx| f(p.entry, p.name, cx));
}

/// Playlist actions (playlist cards, sidebar playlists).
pub fn playlist_items(pl: &Playlist) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let id = pl.id.clone();
    items.push(MenuItem::new("play", "Play", move |_, cx| {
        with_playlist_songs(id.clone(), cx, |songs, name, cx| state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(name), false, cx)))
    }));
    let id = pl.id.clone();
    items.push(MenuItem::new("shuffle", "Shuffle", move |_, cx| {
        with_playlist_songs(id.clone(), cx, |songs, name, cx| state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some(name), true, cx)))
    }));
    let id = pl.id.clone();
    items.push(MenuItem::new("queue", "Play next", move |_, cx| {
        with_playlist_songs(id.clone(), cx, |songs, _, cx| state::player(cx).update(cx, |p, cx| p.play_next(songs, cx)))
    }));
    let id = pl.id.clone();
    items.push(MenuItem::new("list", "Add to queue", move |_, cx| {
        with_playlist_songs(id.clone(), cx, |songs, _, cx| state::player(cx).update(cx, |p, cx| p.add_to_queue(songs, cx)))
    }));
    let id = pl.id.clone();
    items.push(MenuItem::new("download", "Download for offline", move |_, cx| {
        with_playlist_songs(id.clone(), cx, |songs, _, cx| state::download_songs(songs, cx))
    }));
    if !pl.readonly {
        items.push(MenuItem::Separator);
        let (id, name) = (pl.id.clone(), pl.name.clone());
        items.push(MenuItem::new("edit", "Rename…", move |window, cx| crate::ui::dialogs::rename_playlist(id.clone(), name.clone(), window, cx)));
        let (id, name) = (pl.id.clone(), pl.name.clone());
        items.push(MenuItem::Action {
            icon: "trash",
            label: "Delete playlist".into(),
            action: Rc::new(move |_, cx| crate::ui::dialogs::delete_playlist(id.clone(), name.clone(), cx)),
            danger: true,
        });
    }
    items
}

pub fn queue_items(index: usize, song: &Song, cx: &App) -> Vec<MenuItem> {
    let mut items = vec![MenuItem::new("play", "Play", move |_, cx| state::player(cx).update(cx, |p, cx| p.jump(index, cx)))];
    items.push(MenuItem::Action {
        icon: "x",
        label: "Remove from queue".into(),
        action: Rc::new(move |_, cx| crate::ui::queue::remove_with_undo(index, cx)),
        danger: false,
    });
    items.push(MenuItem::Separator);
    let starred = state::starred(&song.id, &song.starred, cx);
    let id = song.id.clone();
    items.push(MenuItem::new(
        if starred { "heart-fill" } else { "heart" },
        if starred { "Remove from favourites" } else { "Add to favourites" },
        move |_, cx| state::set_starred(id.clone(), !starred, cx),
    ));
    if let Some(a) = song.album_id.clone() {
        items.push(MenuItem::new("album", "Go to album", move |_, cx| state::navigate(Route::Album(a.clone()), cx)));
    }
    if let Some(a) = song.artist_id.clone() {
        items.push(MenuItem::new("mic", "Go to artist", move |_, cx| state::navigate(Route::Artist(a.clone()), cx)));
    }
    items
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// The menu panel. `close` runs after an item is chosen.
pub fn render_menu(menu: &MenuState, t: &Theme, close: Action) -> AnyElement {
    let mut col = div()
        .id("ctx-menu")
        .occlude()
        .min_w(px(220.))
        .p(px(6.))
        .rounded(px(12.))
        .bg(t.menu_bg)
        .border_1()
        .border_color(t.border_hi)
        .shadow_lg()
        .flex()
        .flex_col()
        .text_size(px(14.))
        .on_mouse_down_out({
            let close = close.clone();
            move |_, window, cx| close(window, cx)
        });
    for (i, item) in menu.items.iter().enumerate() {
        match item {
            MenuItem::Separator => col = col.child(div().h(px(1.)).my(px(5.)).mx(px(6.)).bg(t.line)),
            MenuItem::Action { icon: ic, label, action, danger } => {
                let action = action.clone();
                let close = close.clone();
                let hover = t.hover;
                let color = if *danger { t.accent } else { t.text };
                col = col.child(
                    div()
                        .id(("menu-item", i))
                        .flex()
                        .items_center()
                        .gap(px(11.))
                        .h(px(34.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_color(color)
                        .hover(move |s| s.bg(hover))
                        .child(crate::ui::kit::icon_w(ic, 16., if *danger { t.accent } else { t.text_2 }, gpui::FontWeight::NORMAL))
                        .child(label.clone())
                        .on_click(move |_, window, cx| {
                            close(window, cx);
                            action(window, cx);
                        }),
                );
            }
        }
    }
    col.into_any_element()
}
