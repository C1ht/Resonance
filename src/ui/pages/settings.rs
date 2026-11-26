//! Settings: appearance, playback (quality, gapless, ReplayGain, speed,
//! output), lyrics, scrobbling (server + direct Last.fm/Libre.fm/custom),
//! AudioMuse-AI, library, servers and keyboard shortcuts.

use gpui::{AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, prelude::*, px};

use crate::config::{self, ReplayGain, Session, Settings, ThemePref, WordSync};
use crate::scrobbler;
use crate::state::{self, fetch};
use crate::theme::{Theme, theme};
use crate::ui::kit::{SmoothScroll, icon, pill};
use crate::ui::pages::{Sticky, pad, page_scroll, page_title};
use crate::ui::text_input::{InputEvent, TextInput};

pub struct SettingsPage {
    scroll: SmoothScroll,
    am_url: Entity<TextInput>,
    am_token: Entity<TextInput>,
    am_server: Entity<TextInput>,
    sc_endpoint: Entity<TextInput>,
    sc_key: Entity<TextInput>,
    sc_secret: Entity<TextInput>,
    sc_user: Entity<TextInput>,
    sc_pass: Entity<TextInput>,
    am_result: Option<Result<String, String>>,
    am_testing: bool,
    sc_result: Option<Result<String, String>>,
    sc_busy: bool,
    scan: Option<(bool, Option<u64>, Option<String>)>,
    eq_bands: [crate::ui::equalizer::BandState; 10],
    discord_id: Entity<TextInput>,
}

/// Saves a settings change and lets the player pick it up.
fn set(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    config::update_settings(f);
    state::player(cx).update(cx, |p, cx| p.reload_settings(cx));
    cx.refresh_windows();
}

impl SettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let s: Settings = config::load("settings.json");
        let mk = |placeholder: &str, value: &str, masked: bool, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut i = TextInput::new(placeholder, masked, cx);
                i.set_text(value, cx);
                i
            })
        };
        let am_url = mk("http://audiomuse.local:8000", &s.audiomuse.url, false, cx);
        let am_token = mk("API token (if authentication is on)", &s.audiomuse.token, true, cx);
        let am_server = mk("Server name (multi-server setups only)", &s.audiomuse.server, false, cx);
        let sc_endpoint = mk("https://example.com/apis/audioscrobbler/2.0/", &s.scrobbler.endpoint, false, cx);
        let sc_key = mk("API key", &s.scrobbler.api_key, false, cx);
        let sc_secret = mk("API secret", &s.scrobbler.api_secret, true, cx);
        let sc_user = mk("Username", &s.scrobbler.username, false, cx);
        let sc_pass = mk("Password (only used to sign in)", "", true, cx);
        for e in [&am_url, &am_token, &am_server] {
            cx.subscribe(e, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Changed) {
                    this.save_audiomuse(cx);
                }
            })
            .detach();
        }
        for e in [&sc_endpoint, &sc_key, &sc_secret] {
            cx.subscribe(e, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Changed) {
                    this.save_scrobbler_fields(cx);
                }
            })
            .detach();
        }
        let discord_id = mk("Application ID", &s.discord_app_id, false, cx);
        cx.subscribe(&discord_id, |_, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Changed) {
                let id = input.read(cx).content.trim().to_string();
                config::update_settings(|s| s.discord_app_id = id.clone());
                let on = config::load::<Settings>("settings.json").discord;
                crate::discord::set(on, id, cx);
            }
        })
        .detach();
        cx.subscribe(&sc_pass, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Submit) {
                this.connect_scrobbler(cx);
            }
        })
        .detach();
        let mut page = Self {
            scroll: SmoothScroll::new(),
            am_url,
            am_token,
            am_server,
            sc_endpoint,
            sc_key,
            sc_secret,
            sc_user,
            sc_pass,
            am_result: None,
            am_testing: false,
            sc_result: None,
            sc_busy: false,
            scan: None,
            eq_bands: Default::default(),
            discord_id,
        };
        page.load_scan(cx);
        page
    }

    fn load_scan(&mut self, cx: &mut Context<Self>) {
        fetch(
            cx,
            |c| c.scan_status(),
            |this: &mut Self, res, cx| {
                if let Ok(st) = res {
                    let scanning = st.0;
                    this.scan = Some(st);
                    if scanning {
                        // poll while the server scans
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                            let _ = this.update(cx, |this, cx| this.load_scan(cx));
                        })
                        .detach();
                    }
                }
            },
        );
    }

    fn save_audiomuse(&mut self, cx: &mut Context<Self>) {
        let url = self.am_url.read(cx).content.trim().to_string();
        let token = self.am_token.read(cx).content.trim().to_string();
        let server = self.am_server.read(cx).content.trim().to_string();
        config::update_settings(|s| {
            s.audiomuse.url = url;
            s.audiomuse.token = token;
            s.audiomuse.server = server;
        });
        self.am_result = None;
        cx.notify();
    }

    fn save_scrobbler_fields(&mut self, cx: &mut Context<Self>) {
        let ep = self.sc_endpoint.read(cx).content.trim().to_string();
        let key = self.sc_key.read(cx).content.trim().to_string();
        let secret = self.sc_secret.read(cx).content.trim().to_string();
        config::update_settings(|s| {
            if s.scrobbler.service == "custom" {
                s.scrobbler.endpoint = ep;
            }
            s.scrobbler.api_key = key;
            s.scrobbler.api_secret = secret;
        });
    }

    fn connect_scrobbler(&mut self, cx: &mut Context<Self>) {
        self.save_scrobbler_fields(cx);
        let cfg = config::load::<Settings>("settings.json").scrobbler;
        let user = self.sc_user.read(cx).content.trim().to_string();
        let pass = self.sc_pass.read(cx).content.to_string();
        if cfg.api_key.is_empty() || cfg.api_secret.is_empty() || user.is_empty() || pass.is_empty() {
            self.sc_result = Some(Err("Fill in the API key, secret, username and password".into()));
            return cx.notify();
        }
        self.sc_busy = true;
        cx.notify();
        fetch(
            cx,
            move |_| scrobbler::connect(&cfg, &user, &pass),
            |this: &mut Self, res, cx| {
                this.sc_busy = false;
                match res {
                    Ok((key, name)) => {
                        config::update_settings(|s| {
                            s.scrobbler.session_key = key;
                            s.scrobbler.username = name.clone();
                            s.scrobbler.enabled = true;
                        });
                        this.sc_pass.update(cx, |i, cx| i.set_text("", cx));
                        this.sc_result = Some(Ok(format!("Signed in as {name}")));
                        cx.background_executor().spawn(async { scrobbler::flush() }).detach();
                    }
                    Err(e) => this.sc_result = Some(Err(e.to_string())),
                }
            },
        );
    }
}

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

fn group(title: &str, t: &Theme, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .mb(px(28.))
        .child(div().text_size(px(19.)).font_weight(gpui::FontWeight::BOLD).mb(px(10.)).child(title.to_string()))
        .child(div().rounded(px(14.)).bg(t.panel_2).p(px(6.)).flex().flex_col().children(rows))
        .into_any_element()
}

fn row(t: &Theme, label: &str, hint: &str, control: AnyElement) -> AnyElement {
    // the control drops under the label when the window is too narrow for both
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(20.))
        .gap_y(px(10.))
        .px(px(14.))
        .py(px(12.))
        .child(
            div()
                .flex_1()
                .min_w(px(180.))
                .child(div().text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).child(label.to_string()))
                .when(!hint.is_empty(), |d| d.child(div().text_size(px(13.)).text_color(t.text_2).child(hint.to_string()))),
        )
        .child(control)
        .into_any_element()
}

fn toggle(id: &'static str, on: bool, t: &Theme, f: impl Fn(&mut App) + 'static) -> AnyElement {
    div()
        .id(id)
        .w(px(42.))
        .h(px(24.))
        .flex_none()
        .rounded_full()
        .p(px(3.))
        .bg(if on { t.accent } else { t.track })
        .cursor_pointer()
        .flex()
        .when(on, |d| d.justify_end())
        .on_click(move |_, _, cx| f(cx))
        .child(div().size(px(18.)).rounded_full().bg(gpui::white()))
        .into_any_element()
}

/// A row of mutually exclusive options.
fn segmented<T: PartialEq + Copy + 'static>(
    id: &'static str,
    options: &[(T, &str)],
    current: T,
    t: &Theme,
    f: impl Fn(T, &mut App) + 'static,
) -> AnyElement {
    let f = std::rc::Rc::new(f);
    div()
        .flex()
        .flex_wrap()
        .max_w_full()
        .p(px(3.))
        .gap(px(2.))
        .rounded(px(10.))
        .bg(t.input_bg)
        .children(options.iter().enumerate().map(|(i, (v, label))| {
            let on = *v == current;
            let v = *v;
            let f = f.clone();
            div()
                .id((id, i))
                .px(px(12.))
                .h(px(30.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(13.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if on { t.text } else { t.text_2 })
                .when(on, |d| d.bg(t.secondary_hover))
                .on_click(move |_, _, cx| f(v, cx))
                .child(label.to_string())
        }))
        .into_any_element()
}

fn field(input: &Entity<TextInput>, t: &Theme) -> AnyElement {
    div().w(px(340.)).max_w_full().h(px(38.)).px(px(12.)).flex().items_center().rounded(px(9.)).bg(t.input_bg).child(input.clone()).into_any_element()
}

fn note(t: &Theme, r: &Result<String, String>) -> AnyElement {
    let (text, ok) = match r {
        Ok(m) => (m.clone(), true),
        Err(m) => (m.clone(), false),
    };
    div().px(px(14.)).pb(px(10.)).text_size(px(13.5)).text_color(if ok { t.text_2 } else { t.accent }).child(text).into_any_element()
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll.tick(cx.entity_id(), window);
        let t = theme(cx);
        let s: Settings = config::load("settings.json");

        let appearance = group(
            "Appearance",
            &t,
            vec![row(
                &t,
                "Theme",
                "",
                segmented("theme", &[(ThemePref::System, "System"), (ThemePref::Light, "Light"), (ThemePref::Dark, "Dark")], s.theme, &t, |v, cx| {
                    state::switch_theme(v, cx);
                }),
            )],
        );

        let mut desktop_rows = vec![
            row(
                &t,
                "Song notifications",
                "Show a desktop notification when the song changes while Resonance is in the background",
                toggle("notifications", s.notifications, &t, |cx| set(cx, |s| s.notifications = !s.notifications)),
            ),
            row(
                &t,
                "Tray icon",
                "Play, skip and reopen Resonance from the system tray. While it's on, closing the window keeps the music playing; quit from the tray",
                toggle("tray", s.tray, &t, |cx| {
                    let on = !config::load::<Settings>("settings.json").tray;
                    set(cx, |s| s.tray = on);
                    crate::tray::set_enabled(on, cx);
                }),
            ),
            row(
                &t,
                "Discord status",
                "Show what you're listening to on your Discord profile (title and artist only). Needs the Discord app running",
                toggle("discord", s.discord, &t, |cx| {
                    let st: Settings = config::load("settings.json");
                    let on = !st.discord;
                    set(cx, |s| s.discord = on);
                    crate::discord::set(on, st.discord_app_id, cx);
                }),
            ),
        ];
        if s.discord {
            desktop_rows.push(row(
                &t,
                "Discord application ID",
                "Create an application at discord.com/developers/applications and paste its Application ID here. Its name is what Discord shows after \"Listening to\"",
                field(&self.discord_id, &t),
            ));
        }
        let desktop = group("Desktop", &t, desktop_rows);

        let mut playback = vec![
            row(
                &t,
                "Streaming quality",
                "Ask the server to transcode when streaming (kbps)",
                segmented(
                    "quality",
                    &[(0u32, "Original"), (320, "320"), (256, "256"), (192, "192"), (128, "128"), (96, "96")],
                    s.max_bitrate,
                    &t,
                    |v, cx| set(cx, |s| s.max_bitrate = v),
                ),
            ),
            row(
                &t,
                "Transcode format",
                "Format used when transcoding. “Original” lets the server decide",
                segmented(
                    "format",
                    &[("raw", "Original"), ("opus", "Opus"), ("mp3", "MP3"), ("aac", "AAC")],
                    match s.format.as_str() {
                        "opus" => "opus",
                        "mp3" => "mp3",
                        "aac" => "aac",
                        _ => "raw",
                    },
                    &t,
                    |v, cx| set(cx, |s| s.format = v.to_string()),
                ),
            ),
            row(
                &t,
                "Gapless playback",
                "Preload the next song so albums flow without pauses",
                toggle("gapless", s.gapless, &t, |cx| set(cx, |s| s.gapless = !s.gapless)),
            ),
            row(
                &t,
                "Crossfade",
                "Blend the end of each song into the next. Consecutive tracks of an album stay gapless",
                segmented(
                    "crossfade",
                    &[(0u32, "Off"), (2, "2 s"), (4, "4 s"), (6, "6 s"), (8, "8 s"), (12, "12 s")],
                    s.crossfade.round() as u32,
                    &t,
                    |v, cx| set(cx, |s| s.crossfade = v as f32),
                ),
            ),
            row(
                &t,
                "ReplayGain",
                "Normalise loudness using ReplayGain tags",
                segmented(
                    "rg",
                    &[(ReplayGain::Off, "Off"), (ReplayGain::Track, "Track"), (ReplayGain::Album, "Album")],
                    s.replay_gain,
                    &t,
                    |v, cx| set(cx, |s| s.replay_gain = v),
                ),
            ),
        ];
        if s.replay_gain != ReplayGain::Off {
            let p = s.replay_gain_preamp;
            playback.push(row(
                &t,
                "ReplayGain pre-amp",
                &format!("{}{} dB on top of the ReplayGain value", if p > 0. { "+" } else { "" }, p),
                segmented("preamp", &[(-6i32, "−6"), (-3, "−3"), (0, "0"), (3, "+3"), (6, "+6")], p.round() as i32, &t, |v, cx| {
                    set(cx, |s| s.replay_gain_preamp = v as f32)
                }),
            ));
        }
        playback.push(row(
            &t,
            "Playback speed",
            "Pitch follows speed, like a turntable",
            segmented(
                "speed",
                &[(50u32, "0.5×"), (75, "0.75×"), (100, "1×"), (125, "1.25×"), (150, "1.5×"), (200, "2×")],
                (s.speed * 100.).round() as u32,
                &t,
                |v, cx| state::player(cx).update(cx, |p, cx| p.set_speed(v as f64 / 100., cx)),
            ),
        ));
        playback.push(row(
            &t,
            "Output device",
            if s.output_device.is_empty() { "System default" } else { &s.output_device },
            pill("device", Some("monitor"), "Choose…", false, &t, |_, _, _| {})
                .on_mouse_down(gpui::MouseButton::Left, |ev, _, cx| crate::ui::player_bar::device_menu(ev.position, cx))
                .into_any_element(),
        ));
        playback.push(row(
            &t,
            "Sync play queue",
            "Save your queue to the server so you can resume on another device",
            toggle("sync-queue", s.sync_queue, &t, |cx| set(cx, |s| s.sync_queue = !s.sync_queue)),
        ));
        let playback = group("Playback", &t, playback);
        // equalizer: live while dragging (the player's in-memory settings, not the file)
        let eq_on = state::player(cx).read(cx).settings.eq_enabled;
        let equalizer = group(
            "Equalizer",
            &t,
            vec![
                row(
                    &t,
                    "Equalizer",
                    "Shape the sound with a preset or by dragging the bands. Double-click a band to reset it",
                    toggle("eq-on", eq_on, &t, |cx| {
                        state::player(cx).update(cx, |p, cx| {
                            let g = p.settings.eq_gains;
                            p.set_equalizer(!p.settings.eq_enabled, g, true, cx)
                        });
                        cx.refresh_windows();
                    }),
                ),
                crate::ui::equalizer::panel(&self.eq_bands, &t, cx),
            ],
        );

        let lyrics = group(
            "Lyrics",
            &t,
            vec![
                row(
                    &t,
                    "Find lyrics online",
                    "When the server has no synced lyrics, look the song up on LRCLIB (sends artist, title and album)",
                    toggle("online-lyrics", s.online_lyrics, &t, |cx| set(cx, |s| s.online_lyrics = !s.online_lyrics)),
                ),
                row(
                    &t,
                    "Word-by-word lyrics",
                    "Exact timing from enhanced LRC files when present; “Always” estimates it for line-synced lyrics",
                    segmented(
                        "words",
                        &[(WordSync::Auto, "Always"), (WordSync::Exact, "When exact"), (WordSync::Off, "Off")],
                        s.word_sync,
                        &t,
                        |v, cx| set(cx, |s| s.word_sync = v),
                    ),
                ),
            ],
        );

        // scrobbling
        let (pending, last_error) = scrobbler::status();
        let sc = s.scrobbler.clone();
        let connected = !sc.session_key.is_empty();
        let mut scrobbling = vec![
            row(
                &t,
                "Scrobble to your server",
                "Updates play counts on the server, and Last.fm / ListenBrainz if they're set up there",
                toggle("scrobble", s.scrobble, &t, |cx| set(cx, |s| s.scrobble = !s.scrobble)),
            ),
            row(
                &t,
                "Scrobble directly",
                "Send plays straight to Last.fm, Libre.fm or a compatible server (Maloja, Koito…)",
                segmented(
                    "sc-service",
                    &[("lastfm", "Last.fm"), ("librefm", "Libre.fm"), ("custom", "Custom")],
                    match sc.service.as_str() {
                        "librefm" => "librefm",
                        "custom" => "custom",
                        _ => "lastfm",
                    },
                    &t,
                    |v, cx| {
                        set(cx, |s| {
                            s.scrobbler.service = v.to_string();
                            s.scrobbler.session_key.clear();
                            match v {
                                "lastfm" => s.scrobbler.endpoint = scrobbler::LASTFM.into(),
                                "librefm" => s.scrobbler.endpoint = scrobbler::LIBREFM.into(),
                                _ => {}
                            }
                        })
                    },
                ),
            ),
        ];
        if sc.service == "custom" {
            scrobbling.push(row(&t, "API address", "The Last.fm-compatible API root", field(&self.sc_endpoint, &t)));
        }
        scrobbling.push(row(&t, "API key", "From your account's API settings (Last.fm: last.fm/api/account/create)", field(&self.sc_key, &t)));
        scrobbling.push(row(&t, "API secret", "", field(&self.sc_secret, &t)));
        if connected {
            let status = match (pending, &last_error) {
                (_, Some(e)) => format!("Last error: {e}"),
                (0, None) => "Up to date".into(),
                (n, None) => format!("{n} scrobbles waiting to be sent"),
            };
            scrobbling.push(row(
                &t,
                &format!("Signed in as {}", sc.username),
                &status,
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(toggle("sc-enabled", sc.enabled, &t, |cx| set(cx, |s| s.scrobbler.enabled = !s.scrobbler.enabled)))
                    .child(pill("sc-out", None, "Sign out", false, &t, |_, _, cx| set(cx, |s| s.scrobbler.session_key.clear())))
                    .into_any_element(),
            ));
        } else {
            scrobbling.push(row(&t, "Username", "", field(&self.sc_user, &t)));
            scrobbling.push(row(
                &t,
                "Password",
                "Used once to get a session key; never stored",
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(230.))
                            .max_w_full()
                            .h(px(38.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(9.))
                            .bg(t.input_bg)
                            .child(self.sc_pass.clone()),
                    )
                    .child(pill(
                        "sc-in",
                        None,
                        if self.sc_busy { "Signing in…" } else { "Sign in" },
                        true,
                        &t,
                        cx.listener(|this, _, _, cx| this.connect_scrobbler(cx)),
                    ))
                    .into_any_element(),
            ));
        }
        if let Some(r) = &self.sc_result {
            scrobbling.push(note(&t, r));
        }
        let scrobbling = group("Scrobbling", &t, scrobbling);

        let mut am_rows = vec![
            row(
                &t,
                "AudioMuse-AI address",
                "Sonic recommendations from your own files. Leave empty to use the server's similar songs",
                field(&self.am_url, &t),
            ),
            row(&t, "API token", "Only needed when AudioMuse-AI has authentication enabled", field(&self.am_token, &t)),
            row(&t, "Server", "Which media server to scope results to, if AudioMuse-AI serves several", field(&self.am_server, &t)),
            div()
                .px(px(14.))
                .py(px(10.))
                .child(pill(
                    "am-test",
                    None,
                    if self.am_testing { "Testing…" } else { "Test connection" },
                    false,
                    &t,
                    cx.listener(|this, _, _, cx| {
                        this.save_audiomuse(cx);
                        this.am_testing = true;
                        fetch(
                            cx,
                            |c| crate::audiomuse::test(c),
                            |this: &mut Self, res, _| {
                                this.am_testing = false;
                                this.am_result = Some(res.map_err(|e| e.to_string()));
                            },
                        );
                    }),
                ))
                .into_any_element(),
        ];
        if let Some(r) = &self.am_result {
            am_rows.push(note(&t, r));
        }
        let recommendations = group("Recommendations", &t, am_rows);

        let scan_desc = match &self.scan {
            Some((true, n, _)) => format!("Scanning… {} songs so far", n.map(|n| n.to_string()).unwrap_or_default()),
            Some((false, n, last)) => format!(
                "{} songs{}",
                n.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                last.as_deref().map(|l| format!(" · last scanned {}", &l[..l.len().min(10)])).unwrap_or_default()
            ),
            None => "Scan your music folder for changes".into(),
        };
        let library = group(
            "Library",
            &t,
            vec![
                row(
                    &t,
                    "Library scan",
                    &scan_desc,
                    pill(
                        "scan",
                        Some("refresh"),
                        "Scan now",
                        false,
                        &t,
                        cx.listener(|_, _, _, cx| {
                            fetch(
                                cx,
                                |c| c.start_scan(),
                                |this: &mut Self, res, cx| match res {
                                    Ok(()) => {
                                        state::toast("Library scan started", cx);
                                        this.load_scan(cx);
                                    }
                                    Err(e) => state::toast(format!("Couldn't start a scan: {e}"), cx),
                                },
                            );
                        }),
                    )
                    .into_any_element(),
                ),
                {
                    let (songs, size) = crate::offline::list();
                    row(
                        &t,
                        "Offline storage",
                        &format!("{} · {}", crate::ui::kit::plural(songs.len() as u32, "song"), crate::offline::fmt_bytes(size)),
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(pill("offline-folder", Some("folder"), "Open folder", false, &t, |_, _, cx| {
                                cx.open_with_system(&crate::offline::folder())
                            }))
                            .child(pill("offline-manage", None, "Manage", false, &t, |_, _, cx| state::navigate(state::Route::Downloaded, cx)))
                            .into_any_element(),
                    )
                },
                row(
                    &t,
                    "Clear cache",
                    "Rebuild today's mixes and reload Home",
                    pill("clear-cache", Some("trash"), "Clear", false, &t, |_, _, cx| {
                        let _ = std::fs::remove_file(config::path("mixes.json"));
                        state::with_shell_pub(cx, |shell, cx| shell.reset_home(cx));
                        state::toast("Cache cleared", cx);
                    })
                    .into_any_element(),
                ),
            ],
        );

        // servers
        let session: Session = config::load("session.json");
        let active = session.active.clone();
        let mut server_rows: Vec<AnyElement> = session
            .servers
            .iter()
            .map(|srv| {
                let is_active = active.as_deref() == Some(srv.id.as_str());
                let (sw, rm) = (srv.clone(), srv.id.clone());
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(14.))
                    .py(px(10.))
                    .child(icon("server", 18., t.text_2))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(14.5)).font_weight(gpui::FontWeight::MEDIUM).truncate().child(srv.name.clone()))
                            .child(div().text_size(px(13.)).text_color(t.text_2).truncate().child(format!("{} · {}", srv.username, srv.url))),
                    )
                    .when(is_active, |d| {
                        d.child(div().text_size(px(13.)).text_color(t.accent).font_weight(gpui::FontWeight::SEMIBOLD).child("Connected"))
                    })
                    .when(!is_active, |d| {
                        d.child(pill(gpui::ElementId::Name(format!("srv-use-{}", srv.id).into()), None, "Switch", false, &t, move |_, _, cx| {
                            let s = sw.clone();
                            state::with_shell_pub(cx, move |shell, cx| shell.switch_server(s, cx));
                        }))
                        .child(pill(
                            gpui::ElementId::Name(format!("srv-rm-{}", srv.id).into()),
                            None,
                            "Remove",
                            false,
                            &t,
                            move |_, window, _| {
                                let mut session: Session = config::load("session.json");
                                session.servers.retain(|x| x.id != rm);
                                config::save("session.json", &session);
                                window.refresh();
                            },
                        ))
                    })
                    .into_any_element()
            })
            .collect();
        server_rows.push(
            div()
                .px(px(14.))
                .py(px(10.))
                .child(pill("srv-add", Some("plus"), "Add a server", false, &t, |_, _, cx| state::with_shell_pub(cx, |shell, cx| shell.logout(cx))))
                .into_any_element(),
        );
        let servers = group("Servers", &t, server_rows);

        let keys = [
            ("Space", "Play / pause"),
            ("Shift + →  /  Shift + ←", "Next / previous track"),
            ("→  /  ←", "Seek 10 seconds"),
            ("↑  /  ↓", "Volume"),
            ("M", "Mute"),
            ("S  /  R", "Shuffle / repeat"),
            ("[  /  ]  /  \\", "Slower / faster / normal speed"),
            ("F  /  L  /  Q", "Now Playing / lyrics / queue"),
            ("Ctrl + F,  Ctrl + K  or  /", "Search"),
            ("Ctrl + B", "Collapse the sidebar"),
            ("Ctrl + M", "Mini player"),
            ("Alt + ←  /  Alt + →", "Back / forward"),
            ("Esc", "Close Now Playing, menus and dialogs"),
        ];
        let shortcuts = group(
            "Keyboard shortcuts",
            &t,
            keys.iter()
                .map(|(k, what)| {
                    div()
                        .flex()
                        .justify_between()
                        .px(px(14.))
                        .py(px(9.))
                        .child(div().text_size(px(14.)).child(what.to_string()))
                        .child(div().text_size(px(13.)).text_color(t.text_2).font_weight(gpui::FontWeight::SEMIBOLD).child(k.to_string()))
                        .into_any_element()
                })
                .collect(),
        );

        let sticky = Sticky::titled("Settings");
        page_scroll(
            sticky,
            "settings-scroll",
            &self.scroll,
            div()
                .px(px(pad()))
                .pb(px(40.))
                .max_w(px(980.))
                .child(page_title("Settings", &t))
                .child(appearance)
                .child(desktop)
                .child(playback)
                .child(equalizer)
                .child(lyrics)
                .child(scrobbling)
                .child(recommendations)
                .child(library)
                .child(servers)
                .child(shortcuts),
            cx,
        )
    }
}
