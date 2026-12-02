//! The app's windows: the main window and the compact player. The app quits
//! when the last window closes, unless the tray icon is on: then closing the
//! main window keeps the music playing, and the tray brings it back.

use gpui::{App, AppContext, Bounds, Global, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px, size};

use crate::ui::mini_window::MiniWindow;
use crate::ui::root::Root;

#[derive(Default)]
pub struct Windows {
    pub main: Option<WindowHandle<Root>>,
    pub mini: Option<WindowHandle<MiniWindow>>,
    /// The tray icon is up: closing every window doesn't quit.
    pub tray: bool,
}

impl Global for Windows {}

/// Call once at startup (before opening windows).
pub fn init(cx: &mut App) {
    cx.set_global(Windows::default());
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    cx.on_window_closed(|cx, id| {
        let w = cx.global_mut::<Windows>();
        if w.main.is_some_and(|h| h.window_id() == id) {
            w.main = None;
        }
        if w.mini.is_some_and(|h| h.window_id() == id) {
            w.mini = None;
        }
        let keep = w.tray;
        if cx.windows().is_empty() && !keep {
            cx.quit();
        }
    })
    .detach();
}

fn focus_allowed() -> bool {
    std::env::var_os("RESONANCE_NO_FOCUS").is_none()
}

/// Shows the main window: brings it forward, or opens it again after it was closed.
pub fn show_main(cx: &mut App) {
    // deferred: often called from inside another window's event handler
    cx.defer(show_main_now);
}

/// Opens the main window right away. At startup, call this rather than
/// [`show_main`]: a deferred call made inside `run` only runs when something else
/// wakes the event loop (a timer, input), which held the first window back by seconds.
pub fn show_main_now(cx: &mut App) {
    if let Some(h) = cx.global::<Windows>().main {
        if h.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("Resonance".into()), ..Default::default() }),
                app_id: Some("resonance-rust".into()),
                window_min_size: Some(size(px(360.), px(420.))),
                focus: focus_allowed(),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Root::new(window, cx)),
        )
        .expect("open window");
    cx.global_mut::<Windows>().main = Some(handle);
    if focus_allowed() {
        cx.activate(true);
    }
}

/// Opens the compact player, or closes it if it's open. Its own app id
/// (`resonance-rust-mini`) lets a window rule keep it on top (Wayland
/// doesn't let apps ask for that themselves).
pub fn toggle_mini(cx: &mut App) {
    cx.defer(toggle_mini_now);
}

fn toggle_mini_now(cx: &mut App) {
    if let Some(h) = cx.global::<Windows>().mini {
        if h.update(cx, |_, window, _| window.remove_window()).is_ok() {
            cx.global_mut::<Windows>().mini = None;
            return;
        }
    }
    let bounds = Bounds::centered(None, size(px(380.), px(116.)), cx);
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Resonance mini player".into()), ..Default::default() }),
            app_id: Some("resonance-rust-mini".into()),
            window_min_size: Some(size(px(260.), px(96.))),
            focus: focus_allowed(),
            ..Default::default()
        },
        |_, cx| cx.new(MiniWindow::new),
    );
    if let Ok(h) = handle {
        cx.global_mut::<Windows>().mini = Some(h);
    }
}
