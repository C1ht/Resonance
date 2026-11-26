//! App-wide state reachable from any view: the API client, the player, the
//! navigator, plus a helper for loading data off the UI thread.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, Context, Entity, Global, Pixels, Point, WeakEntity};

use crate::api::{Client, Song};
use crate::player::Player;
use crate::ui::shell::Shell;

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Home,
    Albums,
    Album(String),
    Artists,
    Artist(String),
    Playlists,
    Playlist(String),
    Favourites,
    Search(String),
    Mix(String),
    Settings,
    Songs,
    Genres,
    Genre(String),
    Folders,
    Folder(String),
    Radio,
    RecentlyAdded,
    MostPlayed,
    Downloaded,
}

pub struct AppState {
    pub client: Option<Arc<Client>>,
    pub player: Entity<Player>,
    pub shell: Option<WeakEntity<Shell>>,
    pub queue_open: bool,
    /// Layout this frame: sidebar shown as an icon rail / queue panel docked.
    pub rail: bool,
    pub queue_docked: bool,
    /// Width the sidebar and docked queue (with its gap) take right now,
    /// mid-animation included.
    pub side_px: f32,
    pub queue_px: f32,
    /// Star/unstar done this session, overriding what lists loaded earlier say.
    pub stars: HashMap<String, bool>,
    /// Ratings set this session (0 = none).
    pub ratings: HashMap<String, u8>,
    pub bus: Entity<crate::ui::dialogs::Bus>,
    pub preview: Option<Entity<crate::preview::Preview>>,
}

impl Global for AppState {}

pub fn client(cx: &App) -> Option<Arc<Client>> {
    cx.global::<AppState>().client.clone()
}

pub fn player(cx: &App) -> Entity<Player> {
    cx.global::<AppState>().player.clone()
}

pub fn navigate(route: Route, cx: &mut App) {
    if let Some(shell) = cx.global::<AppState>().shell.as_ref().and_then(|s| s.upgrade()) {
        shell.update(cx, |shell, cx| shell.navigate(route, cx));
    }
}

/// Is this song/album/artist starred (taking this session's changes into account)?
pub fn starred(id: &str, loaded: &Option<String>, cx: &App) -> bool {
    cx.global::<AppState>().stars.get(id).copied().unwrap_or(loaded.is_some())
}

/// Stars or unstars on the server; the UI updates immediately.
pub fn set_starred(id: String, on: bool, cx: &mut App) {
    cx.global_mut::<AppState>().stars.insert(id.clone(), on);
    cx.refresh_windows();
    if let Some(c) = client(cx) {
        cx.background_executor()
            .spawn(async move {
                if let Err(e) = c.star(&id, on) {
                    eprintln!("[resonance] couldn't {} {id}: {e}", if on { "star" } else { "unstar" });
                }
            })
            .detach();
    }
}

pub fn rating(id: &str, loaded: Option<u8>, cx: &App) -> u8 {
    cx.global::<AppState>().ratings.get(id).copied().unwrap_or(loaded.unwrap_or(0))
}

pub fn set_rating(id: String, r: u8, cx: &mut App) {
    cx.global_mut::<AppState>().ratings.insert(id.clone(), r);
    cx.refresh_windows();
    spawn_app(cx, move |c| c.set_rating(&id, r), |_, _| {});
}

/// Plays a song followed by songs like it (AudioMuse, else the server).
pub fn start_radio(song: Song, cx: &mut App) {
    let s = song.clone();
    spawn_app_any(
        cx,
        move |c| crate::recommend::similar_songs(c, &s, 50),
        move |similar, cx| {
            if similar.is_empty() {
                toast("No similar songs found for this track", cx);
            }
            let mut list = vec![song.clone()];
            list.extend(similar.into_iter().filter(|x| x.id != song.id));
            let label = format!("{} radio", song.title);
            player(cx).update(cx, |p, cx| p.play_songs(list, 0, Some(label), false, cx));
        },
    );
}

/// Content of a popover, rebuilt every frame from the theme.
pub type PopoverContent = std::rc::Rc<dyn Fn(&crate::theme::Theme, &App) -> gpui::AnyElement>;

/// Where a popover sits.
#[derive(Clone, Copy, PartialEq)]
pub enum PopAt {
    /// top-left corner at a window position
    Point(Point<Pixels>),
    /// centred directly above this element (a button)
    Above(gpui::Bounds<Pixels>),
}

/// Opens a popover; with `PopAt::Above(button bounds)` (see `kit::probe`) it
/// sits centred directly above the button, and re-clicking the button closes it.
pub fn open_popover_at(at: PopAt, content: PopoverContent, cx: &mut App) {
    with_shell(cx, |shell, cx| shell.open_popover(at, content, cx));
}

pub fn close_popover(cx: &mut App) {
    with_shell(cx, |shell, cx| shell.close_popover(cx));
}

/// Opens a context menu at a window position.
pub fn open_menu(at: Point<Pixels>, items: Vec<crate::ui::menu::MenuItem>, cx: &mut App) {
    if let Some(shell) = cx.global::<AppState>().shell.as_ref().and_then(|s| s.upgrade()) {
        shell.update(cx, |shell, cx| shell.open_menu(at, items, cx));
    }
}

fn with_shell(cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>)) {
    if let Some(shell) = cx.global::<AppState>().shell.as_ref().and_then(|s| s.upgrade()) {
        shell.update(cx, f);
    }
}

/// A short message above the player bar.
pub fn toast(msg: impl Into<String>, cx: &mut App) {
    let msg = msg.into();
    with_shell(cx, |shell, cx| shell.show_toast(msg, cx));
}

/// A message with an Undo button that runs `undo`.
pub fn toast_undo(msg: impl Into<String>, undo: impl Fn(&mut App) + 'static, cx: &mut App) {
    let msg = msg.into();
    let undo: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(undo);
    with_shell(cx, |shell, cx| shell.show_toast_with(msg, Some(undo), cx));
}

/// Shows a modal dialog (any view); `close_dialog` dismisses it.
pub fn open_dialog(view: gpui::AnyView, cx: &mut App) {
    with_shell(cx, |shell, cx| shell.set_dialog(Some(view), cx));
}

pub fn close_dialog(cx: &mut App) {
    with_shell(cx, |shell, cx| shell.set_dialog(None, cx));
}

pub fn with_shell_pub(cx: &mut App, f: impl FnOnce(&mut Shell, &mut Context<Shell>)) {
    with_shell(cx, f);
}

/// Switches theme with the animated transition (from the last click).
pub fn switch_theme(pref: crate::config::ThemePref, cx: &mut App) {
    with_shell(cx, |shell, cx| shell.switch_theme(pref, cx));
}

/// Reloads the sidebar's playlist list (after creating, renaming, deleting).
pub fn refresh_playlists(cx: &mut App) {
    with_shell(cx, |shell, cx| shell.reload_playlists(cx));
}

/// Runs a blocking call off the UI thread, then `done` on the UI thread (no view needed).
pub fn spawn_app<T: Send + 'static>(
    cx: &mut App,
    call: impl FnOnce(&Client) -> Result<T> + Send + 'static,
    done: impl FnOnce(T, &mut App) + 'static,
) {
    let Some(client) = client(cx) else { return };
    cx.spawn(async move |cx| {
        let res = cx.background_executor().spawn(async move { call(&client) }).await;
        match res {
            Ok(v) => {
                let _ = cx.update(|cx| done(v, cx));
            }
            Err(e) => eprintln!("[resonance] {e}"),
        }
    })
    .detach();
}

/// Like [`spawn_app`] for calls that can't fail.
pub fn spawn_app_any<T: Send + 'static>(cx: &mut App, call: impl FnOnce(&Client) -> T + Send + 'static, done: impl FnOnce(T, &mut App) + 'static) {
    spawn_app(cx, move |c| Ok(call(c)), done);
}

/// Downloads songs for offline playback, refreshing the UI as they arrive.
pub fn download_songs(songs: Vec<Song>, cx: &mut App) {
    let Some(c) = client(cx) else { return };
    let n = songs.iter().filter(|s| !crate::offline::is_downloaded(&s.id)).count();
    if n == 0 {
        return toast("Already downloaded", cx);
    }
    crate::offline::download((*c).clone(), songs, || {});
    toast(if n == 1 { "Downloading 1 song".to_string() } else { format!("Downloading {n} songs") }, cx);
    // the worker runs on its own thread: repaint while it works
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let busy = crate::offline::busy();
            cx.update(|cx| cx.refresh_windows());
            if !busy {
                break;
            }
        }
    })
    .detach();
}

/// Something being fetched from the server.
pub enum Loadable<T> {
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Loadable<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Loadable::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// Runs a blocking API call on the background executor, then hands the result
/// back to the view on the UI thread.
pub fn fetch<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    call: impl FnOnce(&Client) -> Result<T> + Send + 'static,
    done: impl FnOnce(&mut V, Result<T>, &mut Context<V>) + 'static,
) {
    let Some(client) = client(cx) else { return };
    cx.spawn(async move |this, cx| {
        let res = cx.background_executor().spawn(async move { call(&client) }).await;
        let _ = this.update(cx, |view, cx| {
            done(view, res, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Like [`fetch`], storing the result in a `Loadable` field.
pub fn load_into<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    call: impl FnOnce(&Client) -> Result<T> + Send + 'static,
    field: impl FnOnce(&mut V) -> &mut Loadable<T> + 'static,
) {
    fetch(cx, call, move |v, res, _| {
        *field(v) = match res {
            Ok(t) => Loadable::Ready(t),
            Err(e) => Loadable::Failed(e.to_string()),
        };
    });
}
