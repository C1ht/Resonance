//! Tray icon (StatusNotifierItem, shown by waybar, KDE, GNOME with the
//! AppIndicator extension…). Left click shows the window, middle click
//! plays/pauses, and the menu has the transport, the compact player and
//! Quit. While it's on, closing the main window keeps the music playing.
//! `RESONANCE_NO_TRAY=1` keeps test runs out of the user's tray.

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, Global};

use crate::player::PlayerEvent;
use crate::state;

enum TrayCmd {
    Show,
    Mini,
    Toggle,
    Next,
    Prev,
    Quit,
}

struct ResTray {
    tx: UnboundedSender<TrayCmd>,
    title: String,
    artist: String,
    playing: bool,
}

/// The app icon as ARGB32 pixmaps, for trays that can't find it by name.
fn pixmaps() -> Vec<ksni::Icon> {
    [&include_bytes!("../assets/app-icons/32x32.png")[..], &include_bytes!("../assets/app-icons/64x64.png")[..]]
        .iter()
        .filter_map(|bytes| {
            let img = image::load_from_memory(bytes).ok()?.to_rgba8();
            let (w, h) = img.dimensions();
            let data = img.pixels().flat_map(|p| [p.0[3], p.0[0], p.0[1], p.0[2]]).collect();
            Some(ksni::Icon { width: w as i32, height: h as i32, data })
        })
        .collect()
}

impl ksni::Tray for ResTray {
    fn id(&self) -> String {
        "resonance-rust".into()
    }
    fn title(&self) -> String {
        "Resonance".into()
    }
    fn icon_name(&self) -> String {
        "resonance-rust".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        pixmaps()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: if self.title.is_empty() { "Resonance".into() } else { self.title.clone() },
            description: self.artist.clone(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.unbounded_send(TrayCmd::Show);
    }
    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.unbounded_send(TrayCmd::Toggle);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{MenuItem, StandardItem};
        let item = |label: &str, cmd: fn() -> TrayCmd| -> MenuItem<Self> {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |t: &mut Self| {
                    let _ = t.tx.unbounded_send(cmd());
                }),
                ..Default::default()
            }
            .into()
        };
        let mut items = Vec::new();
        if !self.title.is_empty() {
            let now = if self.artist.is_empty() { self.title.clone() } else { format!("{} — {}", self.title, self.artist) };
            // underscores mark access keys in tray menus: double them to show them
            items.push(StandardItem { label: now.replace('_', "__"), enabled: false, ..Default::default() }.into());
            items.push(MenuItem::Separator);
        }
        items.push(item(if self.playing { "Pause" } else { "Play" }, || TrayCmd::Toggle));
        items.push(item("Next", || TrayCmd::Next));
        items.push(item("Previous", || TrayCmd::Prev));
        items.push(MenuItem::Separator);
        items.push(item("Show Resonance", || TrayCmd::Show));
        items.push(item("Mini player", || TrayCmd::Mini));
        items.push(MenuItem::Separator);
        items.push(item("Quit", || TrayCmd::Quit));
        items
    }
}

#[derive(Default)]
struct TrayState {
    handle: Option<ksni::blocking::Handle<ResTray>>,
    /// bumps on every enable/disable, so a slow start that's no longer wanted is dropped
    generation: u64,
}

impl Global for TrayState {}

/// Keeps the tray's title and play state in sync with the player.
pub fn init(cx: &mut App) {
    cx.set_global(TrayState::default());
    let player = state::player(cx);
    cx.subscribe(&player, |player, _: &PlayerEvent, cx| {
        let p = player.read(cx);
        let (title, artist, playing) = match (&p.radio, p.current()) {
            (Some(r), _) => (r.name.clone(), "Live radio".to_string(), p.playing),
            (None, Some(s)) => (s.title.clone(), s.artist.clone().unwrap_or_default(), p.playing),
            _ => (String::new(), String::new(), false),
        };
        if let Some(h) = &cx.global::<TrayState>().handle {
            h.update(|t| {
                t.title = title;
                t.artist = artist;
                t.playing = playing;
            });
        }
    })
    .detach();
}

/// Shows or removes the tray icon.
pub fn set_enabled(on: bool, cx: &mut App) {
    if std::env::var_os("RESONANCE_NO_TRAY").is_some() {
        return;
    }
    let st = cx.global_mut::<TrayState>();
    st.generation += 1;
    let generation = st.generation;
    if !on {
        if let Some(h) = st.handle.take() {
            let _ = h.shutdown();
        }
        cx.global_mut::<crate::windows::Windows>().tray = false;
        return;
    }
    if st.handle.is_some() {
        return;
    }
    let (tx, mut rx) = unbounded();
    let tray = ResTray { tx, title: String::new(), artist: String::new(), playing: false };
    let start = cx.background_executor().spawn(async move {
        use ksni::blocking::TrayMethods;
        tray.spawn()
    });
    cx.spawn(async move |cx| {
        let handle = match start.await {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[resonance] tray icon unavailable: {e}");
                return;
            }
        };
        let kept = cx.update(|cx| {
            let st = cx.global_mut::<TrayState>();
            if st.generation != generation {
                let _ = handle.shutdown();
                return false;
            }
            st.handle = Some(handle);
            cx.global_mut::<crate::windows::Windows>().tray = true;
            true
        });
        if !kept {
            return;
        }
        while let Some(cmd) = rx.next().await {
            let _ = cx.update(|cx| match cmd {
                TrayCmd::Show => crate::windows::show_main(cx),
                TrayCmd::Mini => crate::windows::toggle_mini(cx),
                TrayCmd::Toggle => state::player(cx).update(cx, |p, cx| p.toggle(cx)),
                TrayCmd::Next => state::player(cx).update(cx, |p, cx| p.next(cx)),
                TrayCmd::Prev => state::player(cx).update(cx, |p, cx| p.prev(cx)),
                TrayCmd::Quit => cx.quit(),
            });
        }
    })
    .detach();
}
