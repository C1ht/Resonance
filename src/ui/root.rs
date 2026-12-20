//! Top-level view: the login screen until a server is connected, then the app.

use std::sync::Arc;

use gpui::{AnyView, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, div};

use crate::api::{Client, Server};
use crate::config::{self, Session};
use crate::state::{self, AppState};
use crate::ui::login::{Login, LoginEvent};
use crate::ui::shell::{Shell, ShellEvent};

pub struct Root {
    view: AnyView,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // "System" theme follows the desktop's light/dark switch
        window
            .observe_window_appearance(|window, cx| {
                if !crate::theme::system_report(crate::theme::is_dark(window.appearance())) {
                    return;
                }
                let pref = crate::config::load::<crate::config::Settings>("settings.json").theme;
                if pref != crate::config::ThemePref::System {
                    return;
                }
                if cx.global::<crate::state::AppState>().shell.is_some() {
                    state::switch_theme(pref, cx);
                } else {
                    crate::theme::Theme::apply(cx); // login screen: no transition to run
                }
            })
            .detach();
        // song notifications only show while the window is in the background
        crate::notify::WINDOW_ACTIVE.store(window.is_window_active(), std::sync::atomic::Ordering::Relaxed);
        cx.observe_window_activation(window, |_, window, _| {
            crate::notify::WINDOW_ACTIVE.store(window.is_window_active(), std::sync::atomic::Ordering::Relaxed);
        })
        .detach();
        let session: Session = config::load("session.json");
        let view = match session.active_server().cloned() {
            Some(server) => Self::open_shell(server, window, cx),
            None => Self::open_login(window, cx),
        };
        Self { view }
    }

    fn open_login(window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let login = cx.new(|cx| Login::new(window, cx));
        cx.subscribe_in(&login, window, |this, _, ev: &LoginEvent, window, cx| match ev {
            LoginEvent::Connected(server) => {
                let mut session: Session = config::load("session.json");
                session.servers.retain(|s| s.id != server.id);
                session.servers.push(server.clone());
                session.active = Some(server.id.clone());
                config::save("session.json", &session);
                this.view = Self::open_shell(server.clone(), window, cx);
                cx.notify();
            }
        })
        .detach();
        login.into()
    }

    fn open_shell(server: Server, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let client = Arc::new(Client::new(server));
        cx.global_mut::<AppState>().client = Some(client.clone());
        state::player(cx).update(cx, |p, cx| p.set_client(Some(client), cx));
        let shell = cx.new(|cx| Shell::new(window, cx));
        cx.global_mut::<AppState>().shell = Some(shell.downgrade());
        cx.subscribe_in(&shell, window, |this, _, ev: &ShellEvent, window, cx| match ev {
            ShellEvent::Logout => {
                let mut session: Session = config::load("session.json");
                session.active = None;
                config::save("session.json", &session);
                state::player(cx).update(cx, |p, cx| p.set_client(None, cx));
                cx.global_mut::<AppState>().client = None;
                cx.global_mut::<AppState>().shell = None;
                this.view = Self::open_login(window, cx);
                cx.notify();
            }
            ShellEvent::Switch(server) => {
                let mut session: Session = config::load("session.json");
                session.active = Some(server.id.clone());
                config::save("session.json", &session);
                this.view = Self::open_shell(server.clone(), window, cx);
                cx.notify();
            }
        })
        .detach();
        #[cfg(debug_assertions)]
        debug_hooks(cx);
        shell.into()
    }
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // the font (with its fallbacks) for every screen, login included
        div().size_full().font(crate::ui::kit::app_font()).child(self.view.clone())
    }
}

/// Development aid (debug builds only), so the UI can be exercised without
/// clicking (Wayland gives us no input injection):
/// - `RESONANCE_OPEN=album:<id>` (artist:, playlist:, search:<q>, albums, …) opens a page
/// - `RESONANCE_PLAY=<album id>` plays an album (`RESONANCE_TRACK=<n>` to start at
///   track n, `RESONANCE_SEEK=<secs>` to seek once it has opened)
/// - `RESONANCE_NP=lyrics|queue` opens Now Playing
/// - `RESONANCE_MENU=1` opens the current song's context menu
#[cfg(debug_assertions)]
fn debug_hooks(cx: &mut Context<Root>) {
    use std::time::Duration;

    use crate::state::Route;
    use crate::ui::now_playing::NpTab;

    let var = |k: &str| std::env::var(k).ok();
    if let Some(spec) = var("RESONANCE_OPEN") {
        let (kind, id) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
        let route = match kind {
            "album" => Some(Route::Album(id.into())),
            "artist" => Some(Route::Artist(id.into())),
            "playlist" => Some(Route::Playlist(id.into())),
            "albums" => Some(Route::Albums),
            "artists" => Some(Route::Artists),
            "playlists" => Some(Route::Playlists),
            "favourites" => Some(Route::Favourites),
            "search" => Some(Route::Search(id.into())),
            "mix" => Some(Route::Mix(id.into())),
            "settings" => Some(Route::Settings),
            "songs" => Some(Route::Songs),
            "genres" => Some(Route::Genres),
            "folders" => Some(Route::Folders),
            "genre" => Some(Route::Genre(id.into())),
            "radio" => Some(Route::Radio),
            "recent" => Some(Route::RecentlyAdded),
            "most" => Some(Route::MostPlayed),
            "downloaded" => Some(Route::Downloaded),
            _ => None,
        };
        if let Some(r) = route {
            state::navigate(r, cx);
        }
    }
    // types into the sidebar search (opening the drawer in narrow windows) once laid out
    if let Some(q) = var("RESONANCE_TYPE_SEARCH") {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = cx.update(|cx| state::with_shell_pub(cx, move |shell, cx| shell.debug_type_search(q, cx)));
        })
        .detach();
    }
    if let Some(id) = var("RESONANCE_PLAY") {
        let seek: Option<f64> = var("RESONANCE_SEEK").and_then(|s| s.parse().ok());
        let track: usize = var("RESONANCE_TRACK").and_then(|s| s.parse().ok()).unwrap_or(1);
        crate::state::fetch(
            cx,
            move |c| c.album(&id),
            move |_, res, cx| {
                let Ok(a) = res else { return };
                let name = a.name.clone();
                state::player(cx).update(cx, |p, cx| p.play_songs(a.song, track, Some(name), false, cx));
                if let Some(s) = seek {
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(Duration::from_millis(1200)).await;
                        let _ = cx.update(|cx| state::player(cx).update(cx, |p, cx| p.seek(s, cx)));
                    })
                    .detach();
                }
            },
        );
    }
    if let Some(id) = var("RESONANCE_STATION") {
        state::spawn_app_any(cx, crate::stations::list, move |list, cx| {
            if let Some(st) = list.into_iter().find(|s| s.id == id) {
                crate::stations::play(st, cx);
            }
        });
    }
    if let Some(kind) = var("RESONANCE_DIALOG") {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let Some(window) = cx.update(|cx| cx.windows().first().cloned()) else { return };
            let _ = window.update(cx, |_, window, cx| match kind.as_str() {
                "new" => crate::ui::dialogs::new_playlist(vec![], window, cx),
                "delete" => crate::ui::dialogs::delete_playlist("pl-1".into(), "Sunday Slow".into(), cx),
                "speed" => {
                    let vs = window.viewport_size();
                    let at = gpui::point(vs.width - gpui::px(560.), vs.height - gpui::px(230.));
                    crate::ui::player_bar::open_speed_card(crate::state::PopAt::Point(at), cx);
                }
                "quality" => {
                    let p = state::player(cx).read(cx);
                    if let Some(d) = p.current().map(|s| crate::ui::quality::song_badge(s, p.stream.as_ref())) {
                        let vs = window.viewport_size();
                        let at = gpui::point(vs.width - gpui::px(560.), vs.height - gpui::px(160.));
                        crate::state::open_popover_at(
                            crate::state::PopAt::Point(at),
                            std::rc::Rc::new(move |t: &crate::theme::Theme, _: &gpui::App| crate::ui::quality::card(&d, t)),
                            cx,
                        );
                    }
                }
                "info" => {
                    if let Some(s) = state::player(cx).read(cx).current().cloned() {
                        crate::ui::dialogs::SongInfo::open(s, cx);
                    }
                }
                _ => {
                    if let Some(s) = state::player(cx).read(cx).current().cloned() {
                        crate::ui::dialogs::PlaylistPicker::open(vec![s], window, cx);
                    }
                }
            });
        })
        .detach();
    }
    if let Some(album) = var("RESONANCE_PREVIEW") {
        crate::state::fetch(
            cx,
            move |c| c.album(&album),
            |_, res, cx| {
                if let Some(s) = res.ok().and_then(|a| a.song.into_iter().nth(2)) {
                    eprintln!("[debug] previewing {}", s.title);
                    crate::preview::preview(cx).update(cx, |p, cx| p.start(&s, cx));
                }
            },
        );
    }
    if let Some(url) = var("RESONANCE_RADIO") {
        let st = crate::api::RadioStation { id: "debug".into(), name: "Test station".into(), stream_url: url, home_page_url: None };
        state::player(cx).update(cx, |p, cx| p.play_radio(st, cx));
    }
    if let Some(album) = var("RESONANCE_DOWNLOAD") {
        crate::state::fetch(
            cx,
            move |c| c.album(&album),
            |_, res, cx| {
                if let Ok(a) = res {
                    state::download_songs(a.song.into_iter().take(3).collect(), cx);
                }
            },
        );
    }
    if var("RESONANCE_PLAY_DOWNLOADED").is_some() {
        let (songs, _) = crate::offline::list();
        state::player(cx).update(cx, |p, cx| p.play_songs(songs, 0, Some("Downloaded".into()), false, cx));
    }
    if var("RESONANCE_THEME_ANIM").is_some() {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            let _ = cx.update(|cx| {
                state::with_shell_pub(cx, |shell, cx| shell.toggle_theme(cx));
            });
        })
        .detach();
    }
    if let Some(spec) = var("RESONANCE_CLICK") {
        // synthetic clicks inside this window only ("x,y;x,y", negative = from the
        // right/bottom edge, "r" prefix = right click), one every 900 ms after 2.5 s;
        // the real pointer is untouched
        cx.spawn(async move |_, cx| {
            for (k, pt) in spec.split(';').enumerate() {
                cx.background_executor().timer(Duration::from_millis(if k == 0 { 2500 } else { 900 })).await;
                let (button, pt) = match pt.trim().strip_prefix('r') {
                    Some(rest) => (gpui::MouseButton::Right, rest),
                    None => (gpui::MouseButton::Left, pt),
                };
                let mut it = pt.split(',').filter_map(|v| v.trim().parse::<f32>().ok());
                let (Some(x), Some(y)) = (it.next(), it.next()) else { continue };
                let _ = cx.update(|cx| {
                    let Some(handle) = cx.windows().first().copied() else { return };
                    let _ = handle.update(cx, |_, window, cx| {
                        let vs = window.viewport_size();
                        let x = if x < 0. { f32::from(vs.width) + x } else { x };
                        let y = if y < 0. { f32::from(vs.height) + y } else { y };
                        let position = gpui::point(gpui::px(x), gpui::px(y));
                        let down = gpui::MouseDownEvent { button, position, modifiers: Default::default(), click_count: 1, first_mouse: false };
                        window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
                        let up = gpui::MouseUpEvent { button, position, modifiers: Default::default(), click_count: 1 };
                        window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
                    });
                });
            }
        })
        .detach();
    }
    if var("RESONANCE_MINI").is_some() {
        // opens the compact player window once the app is up
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(2000)).await;
            let _ = cx.update(crate::windows::toggle_mini);
        })
        .detach();
    }
    if let Some(spec) = var("RESONANCE_HOVER") {
        // synthetic pointer moves "x,y;x,y" (negative = from the right/bottom), one
        // every 400 ms after 2.5 s, to check hover states and tooltips
        cx.spawn(async move |_, cx| {
            for (k, pt) in spec.split(';').enumerate() {
                cx.background_executor().timer(Duration::from_millis(if k == 0 { 2500 } else { 400 })).await;
                let v: Vec<f32> = pt.split(',').filter_map(|v| v.trim().parse().ok()).collect();
                let [x, y] = v[..] else { continue };
                let _ = cx.update(|cx| {
                    let Some(handle) = cx.windows().first().copied() else { return };
                    let _ = handle.update(cx, |_, window, cx| {
                        let vs = window.viewport_size();
                        let x = if x < 0. { f32::from(vs.width) + x } else { x };
                        let y = if y < 0. { f32::from(vs.height) + y } else { y };
                        let ev = gpui::MouseMoveEvent {
                            position: gpui::point(gpui::px(x), gpui::px(y)),
                            pressed_button: None,
                            modifiers: Default::default(),
                        };
                        window.dispatch_event(gpui::PlatformInput::MouseMove(ev), cx);
                    });
                });
            }
        })
        .detach();
    }
    if let Some(spec) = var("RESONANCE_WHEEL") {
        // synthetic pixel scroll "x,y,dy" (dy > 0 scrolls down) after 2.5 s
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            let v: Vec<f32> = spec.split(',').filter_map(|v| v.trim().parse().ok()).collect();
            let [x, y, dy] = v[..] else { return };
            let _ = cx.update(|cx| {
                let Some(handle) = cx.windows().first().copied() else { return };
                let _ = handle.update(cx, |_, window, cx| {
                    let ev = gpui::ScrollEvent {
                        position: gpui::point(gpui::px(x), gpui::px(y)),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-dy))),
                        modifiers: Default::default(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: Default::default(),
                    };
                    window.dispatch_event(gpui::PlatformInput::Scroll(ev), cx);
                });
            });
        })
        .detach();
    }
    if var("RESONANCE_PANELS").is_some() {
        // toggles the queue and the sidebar after a moment (to see them animate)
        let ms: u64 = var("RESONANCE_PANELS").and_then(|v| v.parse().ok()).unwrap_or(1500);
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = cx.update(|cx| {
                let open = !cx.global::<crate::state::AppState>().queue_open;
                cx.global_mut::<crate::state::AppState>().queue_open = open;
                state::with_shell_pub(cx, |shell, cx| shell.toggle_rail(cx));
                cx.refresh_windows();
            });
        })
        .detach();
    }
    if let Some(tab) = var("RESONANCE_NP") {
        let tab = if tab == "queue" { NpTab::Queue } else { NpTab::Lyrics };
        crate::ui::shell::open_now_playing(tab, cx);
    }
    if var("RESONANCE_MENU").is_some() {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            let _ = cx.update(|cx| {
                if let Some(song) = state::player(cx).read(cx).current().cloned() {
                    let items = crate::ui::menu::song_items(&song, cx);
                    state::open_menu(gpui::point(gpui::px(520.), gpui::px(380.)), items, cx);
                }
            });
        })
        .detach();
    }
}
