//! The signed-in window: sidebar, main panel with back/forward history, the
//! queue panel and the player bar.

use std::time::Duration;

use gpui::{
    AnimationExt as _, AnyView, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement, Render,
    StyleRefinement, Styled, Task, Window, div, prelude::*, px,
};

use crate::api::Playlist;
use crate::config::{self, Settings, ThemePref};
use crate::state::{self, AppState, Loadable, Route};
use crate::theme::{Theme, theme};
use crate::ui::kit::{SmoothScroll, icon, icon_btn};
use crate::ui::menu::{MenuItem, MenuState, render_menu};
use crate::ui::now_playing::{NowPlaying, NpEvent, NpTab};
use crate::ui::pages::{
    album::AlbumPage, albums::AlbumsPage, artist::ArtistPage, artists::ArtistsPage, downloaded::DownloadedPage, favourites::FavouritesPage,
    genres::GenresPage, home::HomePage, mix::MixPage, playlist::PlaylistPage, playlists::PlaylistsPage, radio::RadioPage, search::SearchPage,
    settings::SettingsPage, songs::SongsPage,
};
use crate::ui::player_bar::PlayerBar;
use crate::ui::queue::QueuePanel;
use crate::ui::text_input::{InputEvent, TextInput};

pub enum ShellEvent {
    Logout,
    /// Switch to another saved server.
    Switch(crate::api::Server),
}

impl gpui::EventEmitter<ShellEvent> for Shell {}

pub struct Shell {
    history: Vec<(Route, AnyView)>,
    pos: usize,
    search: Entity<TextInput>,
    search_task: Option<Task<()>>,
    playlists: Loadable<Vec<Playlist>>,
    player_bar: Entity<PlayerBar>,
    queue: Entity<QueuePanel>,
    side_scroll: SmoothScroll,
    focus: FocusHandle,
    menu: Option<MenuState>,
    popover: Option<(state::PopAt, state::PopoverContent)>,
    /// measured size of the open popover (centring needs it), and an id
    /// bumped per open for the fade-in
    pop_size: std::rc::Rc<std::cell::Cell<Option<gpui::Size<gpui::Pixels>>>>,
    pop_gen: usize,
    /// what was just closed by an outside click, so re-clicking its button
    /// toggles it shut instead of reopening it
    pop_closed: Option<(state::PopAt, std::time::Instant)>,
    /// sidebar: 0 = icon rail, 1 = full; queue: 0 = hidden, 1 = docked
    side_anim: Option<Tween>,
    /// small windows: the sidebar slides in over the content (0 = hidden)
    drawer: Tween,
    drawer_open: bool,
    /// tiny window this frame (sidebar lives in the drawer)
    tiny: bool,
    /// bumped on every page change, keys the page's fade-in
    nav_gen: usize,
    /// the window is too narrow for the full sidebar (rail or nothing is forced),
    /// so "expand" opens the drawer instead
    forced_compact: bool,
    /// short window this frame (sidebar nav scrolls with the playlists)
    short: bool,
    queue_anim: Option<Tween>,
    /// Theme switch in progress: (origin, start, target theme, switched yet).
    theme_anim: Option<(gpui::Point<gpui::Pixels>, std::time::Instant, Theme, bool)>,
    last_pointer: gpui::Point<gpui::Pixels>,
    dialog: Option<AnyView>,
    /// message, and what "Undo" does (if it can be undone)
    toast: Option<(String, Option<std::rc::Rc<dyn Fn(&mut gpui::App)>>)>,
    toast_task: Option<Task<()>>,
    /// Home is kept alive: lots of sections, and coming back should be instant.
    home: AnyView,
    now_playing: Option<Entity<NowPlaying>>,
    np_open: bool,
}

/// Opens the Now Playing screen on a tab.
pub fn open_now_playing(tab: NpTab, cx: &mut gpui::App) {
    if let Some(shell) = cx.global::<AppState>().shell.as_ref().and_then(|s| s.upgrade()) {
        shell.update(cx, |shell, cx| shell.set_now_playing(Some(tab), cx));
    }
}

/// Shows or hides the queue panel.
pub fn toggle_queue(window: &mut Window, cx: &mut gpui::App) {
    // no room to dock it: show the queue in Now Playing instead
    if f32::from(window.viewport_size().width) < 1000. {
        return open_now_playing(NpTab::Queue, cx);
    }
    let open = !cx.global::<AppState>().queue_open;
    cx.global_mut::<AppState>().queue_open = open;
    let mut s: Settings = config::load("settings.json");
    s.queue_open = open;
    config::save("settings.json", &s);
    window.refresh();
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search", false, cx));
        cx.subscribe(&search, |this: &mut Self, input, ev: &InputEvent, cx| {
            let q = input.read(cx).content.to_string();
            cx.notify(); // the clear button shows while there's text
            match ev {
                InputEvent::Submit => {
                    crate::search::remember(&q);
                    // Enter: done typing, so get the drawer out of the way of the results
                    this.drawer_open = false;
                    this.search_now(q, cx)
                }
                InputEvent::Changed => {
                    // debounce typing
                    this.search_task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(170)).await;
                        let _ = this.update(cx, |this, cx| this.search_now(q, cx));
                    }));
                }
            }
        })
        .detach();
        Self::fetch_playlists(cx);
        let home: AnyView = cx.new(HomePage::new).into();
        let home_keep = home.clone();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            history: vec![(Route::Home, home)],
            pos: 0,
            search,
            search_task: None,
            playlists: Loadable::Loading,
            player_bar: cx.new(PlayerBar::new),
            queue: cx.new(QueuePanel::new),
            side_scroll: SmoothScroll::new(),
            focus,
            menu: None,
            popover: None,
            pop_size: Default::default(),
            pop_gen: 0,
            pop_closed: None,
            side_anim: None,
            drawer: Tween::at(0.),
            drawer_open: false,
            tiny: false,
            nav_gen: 0,
            forced_compact: false,
            short: false,
            queue_anim: None,
            theme_anim: None,
            last_pointer: gpui::point(px(0.), px(0.)),
            dialog: None,
            toast: None,
            toast_task: None,
            home: home_keep,
            now_playing: None,
            np_open: false,
        }
    }

    pub fn switch_server(&mut self, server: crate::api::Server, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::Switch(server));
    }

    pub fn logout(&mut self, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::Logout);
    }

    /// Rebuilds Home (after clearing caches).
    pub fn reset_home(&mut self, cx: &mut Context<Self>) {
        self.home = cx.new(HomePage::new).into();
        for entry in self.history.iter_mut() {
            if entry.0 == Route::Home {
                entry.1 = self.home.clone();
            }
        }
        cx.notify();
    }

    pub fn show_toast(&mut self, msg: String, cx: &mut Context<Self>) {
        self.show_toast_with(msg, None, cx);
    }

    /// A toast with an Undo button; it stays a little longer so there's time to click.
    pub fn show_toast_with(&mut self, msg: String, undo: Option<std::rc::Rc<dyn Fn(&mut gpui::App)>>, cx: &mut Context<Self>) {
        let ms = if undo.is_some() { 6000 } else { 2600 };
        self.toast = Some((msg, undo));
        self.toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn set_dialog(&mut self, view: Option<AnyView>, cx: &mut Context<Self>) {
        self.dialog = view;
        cx.notify();
    }

    pub fn reload_playlists(&mut self, cx: &mut Context<Self>) {
        Self::fetch_playlists(cx);
    }

    fn fetch_playlists(cx: &mut Context<Self>) {
        crate::state::fetch(
            cx,
            |c| c.playlists(),
            |this: &mut Self, res, _| {
                this.playlists = match res {
                    Ok(v) => {
                        // search matches your playlists by name
                        crate::ui::pages::search::set_playlists(&v);
                        Loadable::Ready(v)
                    }
                    Err(e) => Loadable::Failed(e.to_string()),
                };
            },
        );
    }

    /// Debug: opens the sidebar the way the rail's search button does, then types
    /// `q` into the search box a letter at a time, like a person.
    #[cfg(debug_assertions)]
    pub fn debug_type_search(&mut self, q: String, cx: &mut Context<Self>) {
        if self.forced_compact {
            self.drawer_open = true;
        }
        cx.notify();
        let input = self.search.clone();
        cx.spawn(async move |_, cx| {
            for n in 1..=q.chars().count() {
                cx.background_executor().timer(Duration::from_millis(140)).await;
                let text: String = q.chars().take(n).collect();
                let _ = input.update(cx, |s, cx| {
                    s.set_text(&text, cx);
                    cx.emit(InputEvent::Changed);
                });
            }
        })
        .detach();
    }

    /// Puts `q` in the search box and searches (a recent search clicked).
    pub fn run_search(&mut self, q: String, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text(&q, cx));
        self.search_task = None;
        self.search_now(q, cx);
    }

    pub fn open_popover(&mut self, at: state::PopAt, content: state::PopoverContent, cx: &mut Context<Self>) {
        if let Some((closed, when)) = self.pop_closed.take()
            && closed == at
            && when.elapsed().as_millis() < 250
        {
            return cx.notify(); // the same button that just closed it
        }
        self.popover = Some((at, content));
        self.pop_size.set(None);
        self.pop_gen += 1;
        cx.notify();
    }

    pub fn close_popover(&mut self, cx: &mut Context<Self>) {
        self.popover = None;
        cx.notify();
    }

    pub fn open_menu(&mut self, at: gpui::Point<gpui::Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.menu = Some(MenuState { at, items });
        cx.notify();
    }

    /// `Some(tab)` opens Now Playing on that tab (toggles if already there), `None` closes it.
    pub fn set_now_playing(&mut self, tab: Option<NpTab>, cx: &mut Context<Self>) {
        match tab {
            None => self.np_open = false,
            Some(tab) => {
                let np = match &self.now_playing {
                    Some(np) => np.clone(),
                    None => {
                        let np = cx.new(NowPlaying::new);
                        cx.subscribe(&np, |this, _, ev: &NpEvent, cx| match ev {
                            NpEvent::Close => this.set_now_playing(None, cx),
                        })
                        .detach();
                        self.now_playing = Some(np.clone());
                        np
                    }
                };
                let same = self.np_open && np.read(cx).tab == tab;
                self.np_open = !same;
                np.update(cx, |np, cx| {
                    np.tab = tab;
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    pub fn current(&self) -> &Route {
        &self.history[self.pos].0
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        // following a link from Now Playing or a dialog leaves it
        if self.np_open {
            self.set_now_playing(None, cx);
        }
        self.drawer_open = false;
        self.dialog = None;
        if *self.current() == route {
            return;
        }
        crate::ui::tracks::clear_active();
        // leaving search for a result: that query was worth keeping
        if let Route::Search(q) = self.current() {
            crate::search::remember(q);
        }
        let view: AnyView = match route.clone() {
            Route::Home => self.home.clone(),
            Route::Mix(id) => cx.new(|cx| MixPage::new(id, cx)).into(),
            Route::Settings => cx.new(SettingsPage::new).into(),
            Route::Songs => cx.new(SongsPage::new).into(),
            Route::Genres => cx.new(GenresPage::new).into(),
            Route::Folders => cx.new(|cx| crate::ui::pages::folders::FoldersPage::new(None, cx)).into(),
            Route::Folder(id) => cx.new(|cx| crate::ui::pages::folders::FoldersPage::new(Some(id), cx)).into(),
            Route::Genre(g) => cx.new(|cx| AlbumsPage::of("byGenre", Some(g.clone()), &g, cx)).into(),
            Route::Radio => cx.new(RadioPage::new).into(),
            Route::Downloaded => cx.new(DownloadedPage::new).into(),
            Route::RecentlyAdded => cx.new(|cx| AlbumsPage::of("newest", None, "Recently added", cx)).into(),
            Route::MostPlayed => cx.new(|cx| AlbumsPage::of("frequent", None, "Most played", cx)).into(),
            Route::Albums => cx.new(AlbumsPage::new).into(),
            Route::Album(id) => cx.new(|cx| AlbumPage::new(id, cx)).into(),
            Route::Artists => cx.new(ArtistsPage::new).into(),
            Route::Artist(id) => cx.new(|cx| ArtistPage::new(id, cx)).into(),
            Route::Playlists => cx.new(PlaylistsPage::new).into(),
            Route::Playlist(id) => cx.new(|cx| PlaylistPage::new(id, cx)).into(),
            Route::Favourites => cx.new(FavouritesPage::new).into(),
            Route::Search(q) => cx.new(|cx| SearchPage::new(q, cx)).into(),
        };
        self.history.truncate(self.pos + 1);
        self.history.push((route, view));
        self.pos = self.history.len() - 1;
        self.nav_gen += 1;
        self.sync_search_box(cx);
        cx.notify();
    }

    /// The search box shows the current page's query: it empties when you open a
    /// result or go anywhere else, and Back to a search brings its query back.
    fn sync_search_box(&mut self, cx: &mut Context<Self>) {
        let q = match self.current() {
            Route::Search(q) => q.clone(),
            _ => {
                // a search still waiting out the typing debounce would pull you back
                self.search_task = None;
                String::new()
            }
        };
        if self.search.read(cx).content.as_ref() != q {
            self.search.update(cx, |s, cx| s.set_text(&q, cx));
        }
    }

    fn search_now(&mut self, q: String, cx: &mut Context<Self>) {
        self.search_task = None;
        // keep typing on the same results page instead of stacking history
        let page = self.history[self.pos].1.clone().downcast::<SearchPage>().ok();
        if let (Route::Search(_), Some(page)) = (self.current().clone(), page) {
            page.update(cx, |p, cx| p.set_query(q.clone(), cx));
            self.history[self.pos].0 = Route::Search(q);
            return cx.notify();
        }
        if !q.trim().is_empty() {
            // results arriving while you type in the drawer (narrow windows) mustn't
            // close it under your fingers: navigating normally closes the drawer
            let keep = self.drawer_open;
            self.navigate(Route::Search(q), cx);
            self.drawer_open = keep;
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.pos > 0 {
            self.pos -= 1;
            self.nav_gen += 1;
            self.sync_search_box(cx);
            cx.notify();
        }
    }

    fn forward(&mut self, cx: &mut Context<Self>) {
        if self.pos + 1 < self.history.len() {
            self.pos += 1;
            self.nav_gen += 1;
            self.sync_search_box(cx);
            cx.notify();
        }
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let dark = !theme(cx).dark;
        // landing on the desktop's own look goes back to following it
        let pref = if dark == crate::theme::system_dark(cx) {
            ThemePref::System
        } else if dark {
            ThemePref::Dark
        } else {
            ThemePref::Light
        };
        self.switch_theme(pref, cx);
    }

    /// Saves the preference and animates to it: a circle of the new background
    /// grows from the last click, the theme switches under it, then it fades.
    pub fn switch_theme(&mut self, pref: ThemePref, cx: &mut Context<Self>) {
        config::update_settings(|s| s.theme = pref);
        let target = Theme::for_pref(pref, cx);
        // compare with where a running transition is heading, not what's on screen
        let heading = match self.theme_anim {
            Some((_, _, t, false)) => t.dark,
            _ => theme(cx).dark,
        };
        if target.dark == heading {
            if self.theme_anim.is_none() {
                cx.set_global(target);
                cx.refresh_windows();
            }
            return;
        }
        if matches!(self.theme_anim, Some((_, _, _, false))) {
            // turned back before the switch: no transition at all
            self.theme_anim = None;
            cx.set_global(target);
            return cx.refresh_windows();
        }
        self.theme_anim = Some((self.last_pointer, std::time::Instant::now(), target, false));
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var_os("RESONANCE_NO_FOCUS").is_some() {
            return; // test runs never act on keys (the user may be typing elsewhere)
        }
        let typing = crate::ui::text_input::typing(window, cx);
        let k = &ev.keystroke;
        let (ctrl, alt, shift) = (k.modifiers.control || k.modifiers.platform, k.modifiers.alt, k.modifiers.shift);
        let key = k.key.as_str();
        let player = state::player(cx);
        // navigation and app shortcuts work everywhere
        // keyboard selection in the last-clicked track list
        if !typing && self.dialog.is_none() && self.menu.is_none() && !alt && crate::ui::tracks::handle_key(key, ctrl, cx) {
            return cx.stop_propagation();
        }
        match (key, ctrl, alt) {
            ("left", false, true) => return self.back(cx),
            ("right", false, true) => return self.forward(cx),
            ("b", true, false) => return self.toggle_rail(cx),
            ("m", true, false) => return crate::windows::toggle_mini(cx),
            ("k", true, false) | ("f", true, false) => {
                // the search box lives in the sidebar: bring it out if it's hidden
                if self.forced_compact || config::load::<Settings>("settings.json").sidebar_collapsed {
                    self.expand_sidebar(true, window, cx);
                } else {
                    let f = self.search.read(cx).focus_handle.clone();
                    window.focus(&f, cx);
                }
                return cx.stop_propagation();
            }
            ("escape", ..) => {
                if self.popover.is_some() {
                    self.popover = None;
                } else if self.dialog.is_some() {
                    self.dialog = None;
                } else if self.menu.is_some() {
                    self.menu = None;
                } else if typing {
                    window.focus(&self.focus, cx);
                } else if self.np_open {
                    self.np_open = false;
                } else if self.drawer_open {
                    self.drawer_open = false;
                }
                return cx.notify();
            }
            _ => {}
        }
        if typing || ctrl || alt || self.dialog.is_some() || self.menu.is_some() {
            return;
        }
        let handled = match key {
            "space" => {
                player.update(cx, |p, cx| p.toggle(cx));
                true
            }
            "right" if shift => {
                player.update(cx, |p, cx| p.next(cx));
                true
            }
            "left" if shift => {
                player.update(cx, |p, cx| p.prev(cx));
                true
            }
            "right" | "left" => {
                let d = if key == "right" { 10. } else { -10. };
                player.update(cx, |p, cx| {
                    let to = p.live_position() + d;
                    p.seek(to, cx)
                });
                true
            }
            "up" | "down" => {
                let d = if key == "up" { 0.05 } else { -0.05 };
                player.update(cx, |p, cx| {
                    let v = p.volume + d;
                    p.set_volume(v, cx)
                });
                true
            }
            "m" => {
                player.update(cx, |p, cx| p.toggle_mute(cx));
                true
            }
            "[" | "]" | "\\" => {
                player.update(cx, |p, cx| {
                    let s = match key {
                        "[" => p.settings.speed - 0.05,
                        "]" => p.settings.speed + 0.05,
                        _ => 1.,
                    };
                    p.set_speed(s, cx)
                });
                true
            }
            "s" => {
                player.update(cx, |p, cx| p.toggle_shuffle(cx));
                true
            }
            "r" => {
                player.update(cx, |p, cx| p.cycle_repeat(cx));
                true
            }
            "l" => {
                if let Some(s) = player.read(cx).current().cloned() {
                    let on = state::starred(&s.id, &s.starred, cx);
                    state::set_starred(s.id, !on, cx);
                }
                true
            }
            "f" => {
                if self.np_open {
                    self.set_now_playing(None, cx);
                } else if player.read(cx).current().is_some() {
                    self.set_now_playing(Some(NpTab::Lyrics), cx);
                }
                true
            }
            "q" => {
                toggle_queue(window, cx);
                true
            }
            "/" => {
                if self.forced_compact || config::load::<Settings>("settings.json").sidebar_collapsed {
                    self.expand_sidebar(true, window, cx);
                } else {
                    let f = self.search.read(cx).focus_handle.clone();
                    window.focus(&f, cx);
                }
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    pub fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        if self.forced_compact {
            // no room to dock the full sidebar: slide it over the content
            self.drawer_open = !self.drawer_open;
        } else {
            config::update_settings(|s| s.sidebar_collapsed = !s.sidebar_collapsed);
        }
        cx.notify();
    }

    /// Shows the full sidebar (docked if there's room, else as the drawer) and
    /// optionally focuses its search box.
    fn expand_sidebar(&mut self, focus_search: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.forced_compact {
            self.drawer_open = true;
        } else {
            config::update_settings(|s| s.sidebar_collapsed = false);
        }
        if focus_search {
            let f = self.search.read(cx).focus_handle.clone();
            window.focus(&f, cx);
        }
        cx.notify();
    }

    /// The collapsed sidebar: icons only.
    fn rail(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let cur = self.current().clone();
        let item = |id: &'static str, ic: &'static str, route: Route| {
            let active = cur == route;
            let hover = t.hover;
            // the rail is icons only: say what each one is on hover
            let label = match &route {
                Route::Home => "Home",
                Route::Albums => "Albums",
                Route::Artists => "Artists",
                Route::Songs => "Songs",
                Route::Genres => "Genres",
                Route::Folders => "Folders",
                Route::Radio => "Radio",
                Route::Favourites => "Favourites",
                Route::RecentlyAdded => "Recently added",
                Route::MostPlayed => "Most played",
                Route::Downloaded => "Downloaded",
                Route::Playlists => "Playlists",
                Route::Settings => "Settings",
                _ => "",
            };
            div()
                .id(id)
                .tooltip(crate::ui::kit::tip(label, None))
                .w(px(50.))
                .h(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(SIDE_R - SIDE_PAD))
                .cursor_pointer()
                .when(active, |d| d.bg(t.active))
                .hover(move |s| s.bg(hover))
                .child(icon(ic, 20., if active { t.text } else { t.text_2 }))
                .on_click(move |_, _, cx| state::navigate(route.clone(), cx))
        };
        div()
            .w(px(66.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .py(px(12.))
            .gap(px(4.))
            .child(icon_btn("rail-expand", "sidebar", 18., t.text_2, &t, cx.listener(|this, _, window, cx| this.expand_sidebar(false, window, cx))))
            .child(
                // search needs the full sidebar's input: expand it and focus search
                div()
                    .id("rail-search")
                    .tooltip(crate::ui::kit::tip("Search", Some("/")))
                    .w(px(50.))
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(SIDE_R - SIDE_PAD))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover))
                    .child(icon("search", 19., t.text_2))
                    .on_click(cx.listener(|this, _, window, cx| this.expand_sidebar(true, window, cx))),
            )
            .child(div().h(px(6.)))
            .child(
                div().id("rail-scroll").flex_1().min_h_0().w_full().overflow_y_scroll().child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.))
                        .child(item("rail-home", "home", Route::Home))
                        .child(item("rail-albums", "album", Route::Albums))
                        .child(item("rail-artists", "mic", Route::Artists))
                        .child(item("rail-songs", "music", Route::Songs))
                        .child(item("rail-genres", "grid", Route::Genres))
                        .child(item("rail-folders", "folder", Route::Folders))
                        .child(item("rail-radio", "radio", Route::Radio))
                        .child(div().h(px(6.)))
                        .child(item("rail-fav", "heart", Route::Favourites))
                        .child(item("rail-recent", "clock", Route::RecentlyAdded))
                        .child(item("rail-most", "bars", Route::MostPlayed))
                        .child(item("rail-dl", "download", Route::Downloaded))
                        .child(item("rail-pls", "list", Route::Playlists)),
                ),
            )
            .child(item("rail-settings", "settings", Route::Settings))
            .into_any_element()
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let cur = self.current().clone();
        let server = state::client(cx).map(|c| (c.server.name.clone(), c.server.username.clone())).unwrap_or_default();
        let nav = |id: &'static str, ic: &'static str, label: &'static str, route: Route| {
            let active = cur == route;
            let hover = t.hover;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(12.))
                .h(px(36.))
                .px(px(14.))
                .rounded(px(SIDE_R - SIDE_PAD))
                .cursor_pointer()
                .text_size(px(14.5))
                .font_weight(if active { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::MEDIUM })
                .text_color(if active { t.text } else { t.text_2 })
                .when(active, |d| d.bg(t.active))
                .hover(move |s| s.bg(hover))
                .child(crate::ui::kit::icon_w(
                    ic,
                    19.,
                    if active { t.text } else { t.text_2 },
                    if active { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::MEDIUM },
                ))
                .child(label)
                .on_click(move |_, _, cx| state::navigate(route.clone(), cx))
        };
        let playlists: Vec<_> = self
            .playlists
            .ready()
            .map(|list| {
                list.iter()
                    .map(|p| {
                        let route = Route::Playlist(p.id.clone());
                        let active = cur == route;
                        let hover = t.hover;
                        div()
                            .id(gpui::ElementId::Name(format!("side-pl-{}", p.id).into()))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(40.))
                            .px(px(9.))
                            .rounded(px(SIDE_R - SIDE_PAD))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .text_color(if active { t.text } else { t.text_2 })
                            .when(active, |d| d.bg(t.active))
                            .hover(move |s| s.bg(hover))
                            // the playlist's cover (Navidrome builds a mosaic of its songs)
                            .child(
                                div()
                                    .size(px(30.))
                                    .flex_none()
                                    .rounded(px(SIDE_R - SIDE_PAD - 5.))
                                    .bg(t.panel_2)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(match p.cover_art.as_deref() {
                                        // row radius minus its 5px inset
                                        Some(id) => crate::ui::kit::cover(Some(id), 64, SIDE_R - SIDE_PAD - 5., cx),
                                        None => icon("list", 15., t.text_3).into_any_element(),
                                    }),
                            )
                            .child(div().truncate().child(p.name.clone()))
                            .on_mouse_down(gpui::MouseButton::Right, {
                                let p = p.clone();
                                move |ev, _, cx| state::open_menu(ev.position, crate::ui::menu::playlist_items(&p), cx)
                            })
                            .on_click(move |_, _, cx| state::navigate(route.clone(), cx))
                    })
                    .collect()
            })
            .unwrap_or_default();

        // short windows: the nav scrolls together with the playlists, so nothing gets cut off
        let mut nav_block = Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(nav("nav-home", "home", "Home", Route::Home))
                .child(nav("nav-albums", "album", "Albums", Route::Albums))
                .child(nav("nav-artists", "mic", "Artists", Route::Artists))
                .child(nav("nav-songs", "music", "Songs", Route::Songs))
                .child(nav("nav-genres", "grid", "Genres", Route::Genres))
                .child(nav("nav-folders", "folder", "Folders", Route::Folders))
                .child(nav("nav-radio", "radio", "Radio", Route::Radio))
                .child(div().h(px(8.)))
                .child(nav("nav-fav", "heart", "Favourites", Route::Favourites))
                .child(nav("nav-recent", "clock", "Recently added", Route::RecentlyAdded))
                .child(nav("nav-most", "bars", "Most played", Route::MostPlayed))
                .child(nav("nav-downloaded", "download", "Downloaded", Route::Downloaded))
                .child(nav("nav-pls", "list", "Playlists", Route::Playlists))
                .child(
                    div()
                        .mt(px(10.))
                        .mb(px(2.))
                        .pl(px(14.))
                        .pr(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text_3)
                        .child("Your playlists")
                        .child(icon_btn("new-playlist", "plus", 15., t.text_2, &t, |_, window, cx| {
                            crate::ui::dialogs::new_playlist(vec![], window, cx)
                        })),
                )
                .into_any_element(),
        );
        let s2 = self.side_scroll.clone();
        div()
            .w(px(250.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .p(px(SIDE_PAD))
            .gap(px(4.))
            .child(
                div()
                    .relative()
                    .px(px(12.))
                    .pt(px(4.))
                    .pb(px(10.))
                    // collapses to the rail, or closes the drawer when it's shown as one
                    .child(div().absolute().right(px(-2.)).top(px(0.)).child(icon_btn(
                        "collapse",
                        "sidebar",
                        17.,
                        t.text_3,
                        &t,
                        cx.listener(|this, _, _, cx| this.toggle_rail(cx)),
                    )))
                    .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::BOLD).text_color(t.text).truncate().pr(px(30.)).child(server.0))
                    .child(div().text_size(px(12.)).text_color(t.text_3).truncate().child(server.1)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(36.))
                    .px(px(14.))
                    .mb(px(8.))
                    .flex_none()
                    .rounded(px(SIDE_R - SIDE_PAD))
                    .bg(t.input_bg)
                    .child(icon("search", 16., t.text_3))
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .when(!self.search.read(cx).content.is_empty(), |d| {
                        d.mr(px(-8.)).child(
                            crate::ui::kit::icon_btn(
                                "search-clear",
                                "x",
                                13.,
                                t.text_3,
                                &t,
                                cx.listener(|this, _, window, cx| {
                                    this.search.update(cx, |s, cx| s.set_text("", cx));
                                    this.search_task = None;
                                    this.search_now(String::new(), cx);
                                    let f = this.search.read(cx).focus_handle.clone();
                                    window.focus(&f, cx);
                                }),
                            )
                            .size(px(26.)),
                        )
                    }),
            )
            .when(!self.short, |d| d.child(nav_block.take().unwrap_or_else(|| div().into_any_element())))
            .child(
                div().flex_1().min_h_0().child(
                    div().id("side-scroll").size_full().overflow_y_scroll().track_scroll(&self.side_scroll.handle).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .on_scroll(move |ev, _, cx| {
                                if s2.on_wheel(ev, cx) {
                                    cx.stop_propagation();
                                }
                            })
                            .when(self.short, |d| d.child(div().mb(px(2.)).child(nav_block.take().unwrap_or_else(|| div().into_any_element()))))
                            .children(playlists),
                    ),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(8.))
                    .px(px(4.))
                    .border_t_1()
                    .border_color(t.line)
                    .child(icon_btn("logout", "logout", 17., t.text_2, &t, cx.listener(|_, _, _, cx| cx.emit(ShellEvent::Logout))))
                    .child(div().flex_1())
                    .child(icon_btn("settings", "settings", 17., if cur == Route::Settings { t.text } else { t.text_2 }, &t, |_, _, cx| {
                        state::navigate(Route::Settings, cx)
                    }))
                    .child(icon_btn(
                        "theme",
                        if t.dark { "sun" } else { "moon" },
                        17.,
                        t.text_2,
                        &t,
                        cx.listener(|this, _, _, cx| this.toggle_theme(cx)),
                    )),
            )
    }
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.side_scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        // layout: icon rail when collapsed or narrow; the queue only docks when there's room
        let width = f32::from(window.viewport_size().width);
        // tiny windows: no sidebar column at all (it becomes a drawer)
        let tiny = width < 640.;
        self.tiny = tiny;
        self.short = f32::from(window.viewport_size().height) < 840.;
        let rail = config::load::<Settings>("settings.json").sidebar_collapsed || width < 1100.;
        self.forced_compact = width < 1100.;
        if !self.forced_compact {
            self.drawer_open = false;
        }
        let gutter = if tiny { 6. } else { 10. };
        let queue_open = cx.global::<AppState>().queue_open && width >= 1000.;
        // slide the panels instead of snapping them
        let side_t = self.side_anim.get_or_insert_with(|| Tween::at(if rail { 0. } else { 1. }));
        side_t.go(if rail { 0. } else { 1. });
        let queue_t = self.queue_anim.get_or_insert_with(|| Tween::at(if queue_open { 1. } else { 0. }));
        queue_t.go(if queue_open { 1. } else { 0. });
        let (side_a, queue_a) = (self.side_anim.as_ref().unwrap().value(), self.queue_anim.as_ref().unwrap().value());
        if self.side_anim.as_ref().unwrap().moving() || self.queue_anim.as_ref().unwrap().moving() {
            window.request_animation_frame();
        }
        let side_w = 68. + (252. - 68.) * side_a;
        let queue_w = crate::ui::queue::queue_width(width) * queue_a;
        self.drawer.go(if self.drawer_open { 1. } else { 0. });
        let drawer_a = self.drawer.value();
        if self.drawer.moving() {
            window.request_animation_frame();
        }
        {
            let side_px = if tiny { 0. } else { side_w + gutter };
            let queue_px = queue_w + gutter * queue_a;
            let st = cx.global_mut::<AppState>();
            st.rail = rail;
            st.queue_docked = queue_open;
            st.side_px = side_px;
            st.queue_px = queue_px;
            crate::ui::pages::set_main_width(width - gutter * 2. - side_px - queue_px);
        }
        let page = self.history[self.pos].1.clone();
        let can_back = self.pos > 0;
        let can_fwd = self.pos + 1 < self.history.len();

        // the page fills the panel; back/forward float over its top edge and the
        // page's sticky header (see `pages::page_scroll`) fills in behind them
        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(16.))
            .bg(t.panel)
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            // a new page fades in and settles up a few px (the old one is gone at once,
            // so it never feels slower than snapping)
            .child(div().size_full().child(page.cached(StyleRefinement::default().size_full())).with_animation(
                ("page-in", self.nav_gen),
                gpui::Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint()),
                |el, k| el.opacity(0.35 + 0.65 * k).mt(px(8. * (1. - k))),
            ))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(crate::ui::pages::TOP_BAR))
                    .px(px(if tiny { 8. } else { 18. }))
                    .when(tiny, |d| {
                        d.child(icon_btn(
                            "menu",
                            "menu",
                            19.,
                            t.text,
                            &t,
                            cx.listener(|this, _, _, cx| {
                                this.drawer_open = true;
                                cx.notify();
                            }),
                        ))
                    })
                    .child(icon_btn(
                        "back",
                        "chevron-left",
                        18.,
                        if can_back { t.text } else { t.text_3 },
                        &t,
                        cx.listener(|this, _, _, cx| this.back(cx)),
                    ))
                    .child(icon_btn(
                        "fwd",
                        "chevron-right",
                        18.,
                        if can_fwd { t.text } else { t.text_3 },
                        &t,
                        cx.listener(|this, _, _, cx| this.forward(cx)),
                    )),
            );

        // theme transition overlay
        const GROW: f32 = 0.34;
        const FADE: f32 = 0.24;
        let mut theme_overlay = None;
        if let Some((origin, start, target, switched)) = self.theme_anim {
            let e = start.elapsed().as_secs_f32();
            let vs = window.viewport_size();
            if e >= GROW && !switched {
                cx.set_global(target);
                self.theme_anim = Some((origin, start, target, true));
                cx.refresh_windows(); // the mini player too
            }
            if e >= GROW + FADE {
                self.theme_anim = None;
            } else {
                window.request_animation_frame();
                // farthest corner from the origin
                let (ox, oy) = (f32::from(origin.x), f32::from(origin.y));
                let (w, h) = (f32::from(vs.width), f32::from(vs.height));
                let far = [(0., 0.), (w, 0.), (0., h), (w, h)]
                    .iter()
                    .map(|(x, y): &(f32, f32)| ((x - ox).powi(2) + (y - oy).powi(2)).sqrt())
                    .fold(0., f32::max);
                theme_overlay = Some(if e < GROW {
                    let p = e / GROW;
                    let r = far * (1. - (1. - p).powi(3)); // ease-out cubic
                    div().absolute().left(px(ox - r)).top(px(oy - r)).size(px(r * 2.)).rounded_full().bg(target.bg).into_any_element()
                } else {
                    let k = 1. - (e - GROW) / FADE;
                    div().absolute().inset_0().bg(target.bg.opacity(k)).into_any_element()
                });
            }
        }

        div()
            .id("shell")
            .capture_any_mouse_down(cx.listener(|this, ev: &gpui::MouseDownEvent, _, _| this.last_pointer = ev.position))
            .key_context("Shell")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .size_full()
            .bg(t.bg)
            .text_color(t.text)
            .font(crate::ui::kit::app_font())
            .flex()
            .flex_col()
            .p(px(gutter))
            .gap(px(gutter))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(gutter))
                    .when(!tiny, |d| {
                        d.child({
                            // panel chrome at the animated width; while moving, the rail and
                            // the full sidebar crossfade inside it
                            let mut panel = div()
                                .relative()
                                .w(px(side_w))
                                .flex_none()
                                .h_full()
                                .overflow_hidden()
                                .rounded(px(16.))
                                .bg(t.panel)
                                .border_1()
                                .border_color(t.border);
                            if side_a < 0.999 {
                                panel = panel.child(div().absolute().top_0().left_0().h_full().opacity(1. - side_a).child(self.rail(cx)));
                            }
                            if side_a > 0.001 {
                                let full = self.sidebar(cx).into_any_element();
                                panel = panel.child(div().absolute().top_0().left_0().h_full().opacity(side_a).child(full));
                            }
                            panel
                        })
                    })
                    .child(main)
                    .when(queue_a > 0.001, |d| {
                        // slides in from the right: the panel stays 292 wide and is revealed
                        d.child(
                            div()
                                .w(px(queue_w))
                                .ml(px(-10. * (1. - queue_a)))
                                .flex_none()
                                .h_full()
                                .flex()
                                .justify_end()
                                .overflow_hidden()
                                .opacity(queue_a.powf(0.6))
                                .child(div().flex_none().h_full().flex().child(self.queue.clone())),
                        )
                    }),
            )
            .child(self.player_bar.clone())
            // the drawer: the full sidebar sliding over the content, with a scrim
            .when(self.forced_compact && drawer_a > 0.001, |d| {
                let dw = (width - 48.).min(300.);
                let me = cx.entity().downgrade();
                d.child(div().id("drawer-scrim").absolute().inset_0().bg(gpui::black().opacity(0.45 * drawer_a)).occlude().on_click(
                    move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.drawer_open = false;
                            cx.notify();
                        });
                    },
                ))
                .child(
                    div()
                        .id("drawer")
                        .occlude()
                        .absolute()
                        .top(px(gutter))
                        .bottom(px(gutter))
                        .left(px(gutter - (dw + gutter + 20.) * (1. - drawer_a)))
                        .w(px(dw))
                        .rounded(px(16.))
                        .bg(t.menu_bg)
                        .border_1()
                        .border_color(t.border_hi)
                        .shadow_lg()
                        .overflow_hidden()
                        .child(self.sidebar(cx)),
                )
            })
            .when_some(self.now_playing.clone().filter(|_| self.np_open), |d, np| {
                d.child(div().absolute().inset_0().child(np).with_animation(
                    "np-open",
                    gpui::Animation::new(Duration::from_millis(320)).with_easing(gpui::ease_out_quint()),
                    |el, k| el.top(px((1. - k) * 60.)).opacity(k),
                ))
            })
            .when_some(self.dialog.clone(), |d, dialog| {
                d.child(
                    div()
                        .id("dialog-scrim")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(if t.dark { 0.6 } else { 0.35 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(12.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dialog = None;
                            cx.notify();
                        }))
                        // dialogs shrink to fit small windows
                        .child(div().id("dialog-body").max_w_full().max_h_full().flex().on_click(|_, _, cx| cx.stop_propagation()).child(dialog)),
                )
            })
            .when_some(self.toast.clone(), |d, (msg, undo)| {
                let me = cx.entity().downgrade();
                d.child(
                    div().absolute().left_0().right_0().bottom(px(98.)).flex().justify_center().child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .pl(px(16.))
                            .pr(px(if undo.is_some() { 6. } else { 16. }))
                            .py(px(if undo.is_some() { 6. } else { 10. }))
                            .rounded(px(10.))
                            .bg(t.menu_bg)
                            .border_1()
                            .border_color(t.border_hi)
                            .shadow_lg()
                            .text_size(px(14.))
                            .child(msg)
                            .when_some(undo, |d, undo| {
                                let hover = t.hover;
                                // r10 toast, 6px in -> r4 button
                                d.child(
                                    div()
                                        .id("toast-undo")
                                        .px(px(10.))
                                        .h(px(28.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .text_color(t.accent)
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .hover(move |s| s.bg(hover))
                                        .on_click(move |_, _, cx| {
                                            undo(cx);
                                            let _ = me.update(cx, |this, cx| {
                                                this.toast = None;
                                                cx.notify();
                                            });
                                        })
                                        .child("Undo"),
                                )
                            }),
                    ),
                )
            })
            .when_some(self.menu.as_ref(), |d, menu| {
                let me = cx.entity().downgrade();
                let close: crate::ui::menu::Action = std::rc::Rc::new(move |_, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                });
                d.child(
                    gpui::deferred(gpui::anchored().position(menu.at).snap_to_window_with_margin(px(8.)).child(render_menu(menu, &t, close)))
                        .with_priority(10),
                )
            })
            .when_some(self.popover.clone(), |d, (at, content)| {
                let me = cx.entity().downgrade();
                let size_cell = self.pop_size.clone();
                let measured = size_cell.get();
                // centred above the anchor once its size is known (one frame)
                let pos = match at {
                    state::PopAt::Point(p) => p,
                    state::PopAt::Above(b) => match measured {
                        Some(sz) => gpui::point(b.center().x - sz.width / 2., b.top() - px(10.) - sz.height),
                        None => b.origin,
                    },
                };
                if measured.is_none() {
                    window.request_animation_frame();
                }
                let cell = size_cell.clone();
                let measure = gpui::canvas(move |b, _, _| cell.set(Some(b.size)), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
                let card = div()
                    .id("popover")
                    .relative()
                    .occlude()
                    .on_mouse_down_out(move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.pop_closed = this.popover.take().map(|(at, _)| (at, std::time::Instant::now()));
                            cx.notify();
                        });
                    })
                    .child(content(&t, cx))
                    .child(measure);
                let shown = measured.is_some() || matches!(at, state::PopAt::Point(_));
                d.child(
                    gpui::deferred(gpui::anchored().position(pos).snap_to_window_with_margin(px(8.)).child(if shown {
                        card.with_animation(
                            ("pop-in", self.pop_gen),
                            gpui::Animation::new(std::time::Duration::from_millis(140)).with_easing(gpui::ease_out_quint()),
                            |el, f| el.opacity(f).top(px(6. * (1. - f))),
                        )
                        .into_any_element()
                    } else {
                        // measuring frame: laid out but not visible yet
                        div().opacity(0.).child(card).into_any_element()
                    }))
                    .with_priority(10),
                )
            })
            .children(theme_overlay)
    }
}

/// Panel corner radius and the sidebar's inner padding; items inside use
/// `SIDE_R - SIDE_PAD` so their corners run parallel to the panel's.
pub const SIDE_R: f32 = 16.;
pub const SIDE_PAD: f32 = 8.;

/// A 0..1 value easing towards a target over a fixed time.
struct Tween {
    from: f32,
    to: f32,
    start: std::time::Instant,
}

impl Tween {
    const SECS: f32 = 0.32;

    fn at(v: f32) -> Self {
        Self { from: v, to: v, start: std::time::Instant::now() }
    }

    fn go(&mut self, to: f32) {
        if to != self.to {
            self.from = self.value();
            self.to = to;
            self.start = std::time::Instant::now();
        }
    }

    fn progress(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() / Self::SECS).clamp(0., 1.)
    }

    fn value(&self) -> f32 {
        let p = self.progress();
        let e = 1. - (1. - p).powi(3); // ease-out cubic
        self.from + (self.to - self.from) * e
    }

    fn moving(&self) -> bool {
        self.progress() < 1.
    }
}
