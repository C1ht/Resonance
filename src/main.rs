//! Resonance: a Subsonic / Navidrome music player in pure Rust (GPUI).

mod api;
mod audio;
mod audiomuse;
mod color;
mod config;
mod discord;
mod home_data;
mod lyrics;
mod media;
mod notify;
mod offline;
mod palette;
mod player;
mod portal;
mod preview;
mod radio_browser;
mod recommend;
mod scrobbler;
mod search;
mod state;
mod stations;
mod theme;
mod tray;
mod ui;
mod vocals;
mod windows;

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{App, AppContext, AssetSource, SharedString};

use crate::config::Settings;
use crate::player::Player;
use crate::state::AppState;
use crate::theme::Theme;

#[derive(rust_embed::RustEmbed)]
#[folder = "assets"]
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        // "icons/<name>@<stroke>.svg": the icon with its stroke width rewritten,
        // so icons can match the weight of the text beside them
        if let Some(rest) = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg"))
            && let Some((name, w)) = rest.rsplit_once('@')
            && let Ok(w) = w.parse::<f32>()
        {
            let Some(f) = Self::get(&format!("icons/{name}.svg")) else { return Ok(None) };
            let svg = String::from_utf8_lossy(&f.data);
            let re = regex::Regex::new(r#"stroke-width="[0-9.]+""#).expect("regex");
            return Ok(Some(Cow::Owned(re.replace_all(&svg, format!(r#"stroke-width="{w}""#).as_str()).into_owned().into_bytes())));
        }
        Ok(Self::get(path).map(|f| f.data))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Self::iter().filter(|p| p.starts_with(path)).map(|p| SharedString::from(p.to_string())).collect())
    }
}

fn main() {
    // how volume mixers (PulseAudio / pipewire-pulse) name and badge our audio stream
    cpal::set_app_info(cpal::AppInfo { name: "Resonance".into(), icon_name: "resonance-rust".into(), id: "resonance-rust".into() });
    let scheme = portal::color_scheme(); // overlaps with GPUI's startup
    gpui_platform::application()
        .with_assets(Assets)
        .with_http_client(Arc::new(reqwest_client::ReqwestClient::user_agent("Resonance").expect("http client")))
        .run(|cx: &mut App| {
            // Mona Sans, the app's typeface
            let fonts: Vec<Cow<'static, [u8]>> =
                Assets::iter().filter(|p| p.ends_with(".ttf")).filter_map(|p| Assets::get(&p).map(|f| f.data)).collect();
            if let Err(e) = cx.text_system().add_fonts(fonts) {
                eprintln!("[resonance] couldn't load fonts: {e:#}");
            }

            let settings: Settings = config::load("settings.json");
            if let Some(dark) = scheme.wait() {
                theme::set_system_dark(dark);
            }
            cx.set_global(Theme::for_pref(settings.theme, cx));
            let player = Player::new(cx, settings.volume);
            let bus = cx.new(|_| ui::dialogs::Bus);
            cx.set_global(AppState {
                client: None,
                player,
                shell: None,
                queue_open: settings.queue_open,
                rail: settings.sidebar_collapsed,
                queue_docked: settings.queue_open,
                side_px: if settings.sidebar_collapsed { 78. } else { 262. },
                queue_px: if settings.queue_open { 302. } else { 0. },
                stars: Default::default(),
                ratings: Default::default(),
                bus,
                preview: None,
            });
            let preview = preview::Preview::new(cx);
            cx.global_mut::<AppState>().preview = Some(preview);
            ui::cover_cache::init(cx);
            ui::text_input::bind_keys(cx);
            stations::watch(cx);

            windows::init(cx);
            tray::init(cx);
            tray::set_enabled(settings.tray, cx);
            discord::init(cx);
            windows::show_main_now(cx);
        });
}
