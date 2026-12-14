//! The transport bar along the bottom of the window.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, ElementId, Hsla, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Styled, Window,
    canvas, div, prelude::*, px,
};

use crate::player::{Player, Repeat};
use crate::state::{self, Route};
use crate::theme::theme;
use crate::ui::kit::{BoundsCell, cover, fmt_time, icon, icon_btn, probe};

/// A horizontal slider that tracks drags even when the pointer leaves it.
#[derive(Clone, Default)]
pub struct SliderState {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Some(fraction) while dragging.
    drag: Rc<Cell<Option<f32>>>,
    /// Some(fraction) while the pointer is over it.
    hover: Rc<Cell<Option<f32>>>,
    /// When set, a tooltip shows the time (fraction × this many seconds)
    /// under the pointer, so you can aim a seek.
    tip_secs: Rc<Cell<Option<f64>>>,
}

impl SliderState {
    pub fn set_tip_secs(&self, secs: Option<f64>) {
        self.tip_secs.set(secs.filter(|s| *s > 0.));
    }

    pub fn dragging(&self) -> Option<f32> {
        self.drag.get()
    }

    fn frac(&self, x: Pixels) -> f32 {
        match self.bounds.get() {
            Some(b) if b.size.width > px(0.) => ((x - b.origin.x) / b.size.width).clamp(0., 1.),
            _ => 0.,
        }
    }
}

/// `on_change(fraction, finished)`.
pub fn slider(
    id: impl Into<ElementId>,
    value: f32,
    st: &SliderState,
    fill: Hsla,
    track: Hsla,
    on_change: impl Fn(f32, bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_change = Rc::new(on_change);
    let shown = st.drag.get().unwrap_or(value).clamp(0., 1.);
    // time tooltip while hovering or dragging (seek bars)
    let tip = st.tip_secs.get().and_then(|secs| st.drag.get().or(st.hover.get()).map(|f| (f, crate::ui::kit::fmt_time(f as f64 * secs))));
    let (s_down, s_paint) = (st.clone(), st.clone());
    let (cb_down, cb_paint) = (on_change.clone(), on_change);
    div()
        .id(id.into())
        .group("slider")
        .flex_1()
        .h(px(16.))
        .flex()
        .items_center()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let f = s_down.frac(ev.position.x);
            s_down.drag.set(Some(f));
            cb_down(f, false, window, cx);
            window.refresh();
            cx.stop_propagation();
        })
        .child(
            div()
                .relative()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(track)
                // grows a little under the pointer: easier to aim, clearly interactive
                .group_hover("slider", |s| s.h(px(6.)))
                .when(st.drag.get().is_some(), |d| d.h(px(6.)))
                .when_some(tip, |d, (f, label)| {
                    d.child(
                        div().absolute().bottom(px(14.)).left(gpui::relative(f)).ml(px(-26.)).w(px(52.)).flex().justify_center().child(
                            div()
                                .px(px(7.))
                                .py(px(3.))
                                .rounded(px(6.))
                                .bg(gpui::black().opacity(0.82))
                                .text_color(gpui::white())
                                .text_size(px(11.5))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(label),
                        ),
                    )
                })
                .child(div().absolute().left_0().top_0().h_full().w(gpui::relative(shown)).rounded_full().bg(fill))
                .child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .left(gpui::relative(shown))
                        .ml(px(-6.))
                        .size(px(12.))
                        .rounded_full()
                        .bg(fill)
                        .invisible()
                        .group_hover("slider", |s| s.visible())
                        .when(st.drag.get().is_some(), |d| d.visible()),
                )
                .child(
                    canvas(
                        {
                            let s = s_paint.clone();
                            move |b, _, _| s.bounds.set(Some(b))
                        },
                        move |_, _, window, _| {
                            // hover position for the tooltip
                            let s = s_paint.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, _, window, _| {
                                let inside = s.bounds.get().is_some_and(|b| {
                                    let y0 = b.origin.y - px(8.);
                                    let y1 = b.origin.y + b.size.height + px(8.);
                                    ev.position.x >= b.origin.x
                                        && ev.position.x <= b.origin.x + b.size.width
                                        && ev.position.y >= y0
                                        && ev.position.y <= y1
                                });
                                let next = inside.then(|| s.frac(ev.position.x));
                                if next != s.hover.get() && s.tip_secs.get().is_some() {
                                    s.hover.set(next);
                                    window.refresh();
                                }
                            });
                            // follow the pointer anywhere in the window while dragging
                            let s = s_paint.clone();
                            let cb = cb_paint.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, _, window, cx| {
                                if s.drag.get().is_some() {
                                    let f = s.frac(ev.position.x);
                                    s.drag.set(Some(f));
                                    cb(f, false, window, cx);
                                    window.refresh();
                                }
                            });
                            let s = s_paint.clone();
                            let cb = cb_paint.clone();
                            window.on_mouse_event(move |ev: &MouseUpEvent, _, window, cx| {
                                if s.drag.get().is_some() {
                                    let f = s.frac(ev.position.x);
                                    s.drag.set(None);
                                    cb(f, true, window, cx);
                                    window.refresh();
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                ),
        )
}

/// Lists output devices (off the UI thread) and opens a menu to pick one.
pub fn device_menu(at: gpui::Point<gpui::Pixels>, cx: &mut App) {
    let current = state::player(cx).read(cx).settings.output_device.clone();
    let task = cx.background_executor().spawn(async { crate::audio::devices() });
    cx.spawn(async move |cx| {
        let devices = task.await;
        let _ = cx.update(|cx| {
            let mut items = vec![crate::ui::menu::MenuItem::new(if current.is_empty() { "check" } else { "volume" }, "System default", |_, cx| {
                state::player(cx).update(cx, |p, cx| p.set_output_device(String::new(), cx))
            })];
            items.push(crate::ui::menu::MenuItem::Separator);
            for d in devices {
                let id = d.id.clone();
                items.push(crate::ui::menu::MenuItem::new(if current == d.id { "check" } else { "volume" }, d.name, move |_, cx| {
                    let id = id.clone();
                    state::player(cx).update(cx, |p, cx| p.set_output_device(id, cx))
                }));
            }
            state::open_menu(at, items, cx);
        });
    })
    .detach();
}

const MIN_RATE: f64 = 0.5;
const MAX_RATE: f64 = 2.;

/// "1.25×", "1.5×", "2.0×"
pub fn fmt_rate(r: f64) -> String {
    let s = format!("{r:.2}");
    let s = s.strip_suffix('0').unwrap_or(&s).to_string();
    format!("{s}×")
}

pub fn open_speed_card(at: state::PopAt, cx: &mut App) {
    let slider_state = SliderState::default();
    state::open_popover_at(at, std::rc::Rc::new(move |t: &crate::theme::Theme, cx: &App| speed_card(&slider_state, t, cx)), cx);
}

pub fn open_volume_card(at: state::PopAt, cx: &mut App) {
    let slider_state = SliderState::default();
    state::open_popover_at(at, std::rc::Rc::new(move |t: &crate::theme::Theme, cx: &App| volume_card(&slider_state, t, cx)), cx);
}

fn volume_icon(volume: f32, muted: bool) -> &'static str {
    if muted || volume <= 0.001 {
        "volume-mute"
    } else if volume < 0.5 {
        "volume-low"
    } else {
        "volume"
    }
}

/// The volume card (like the original): mute toggle, slider, percentage.
fn volume_card(st: &SliderState, t: &crate::theme::Theme, cx: &App) -> gpui::AnyElement {
    let (volume, muted) = {
        let p = state::player(cx).read(cx);
        (p.volume, p.muted)
    };
    let shown = st.dragging().unwrap_or(if muted { 0. } else { volume });
    div()
        .w(px(224.))
        .p(px(8.))
        .pr(px(16.))
        .rounded_full()
        .bg(t.menu_bg)
        .border_1()
        .border_color(t.border_hi)
        .shadow_lg()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon_btn("vol-mute", volume_icon(volume, muted), 17., if muted { t.accent } else { t.text_2 }, t, |_, _, cx| {
            state::player(cx).update(cx, |p, cx| p.toggle_mute(cx));
            cx.refresh_windows();
        }))
        .child(div().flex_1().flex().child(slider("vol-slider", if muted { 0. } else { volume }, st, t.fill, t.track, |f, _, _, cx| {
            state::player(cx).update(cx, |p, cx| p.set_volume(f, cx));
            cx.refresh_windows();
        })))
        .child(div().w(px(36.)).text_right().text_size(px(12.5)).text_color(t.text_2).child(format!("{}%", (shown * 100.).round() as u32)))
        .into_any_element()
}

/// The playback speed card: value, slider (0.5–2×, 0.05 steps) and presets.
fn speed_card(st: &SliderState, t: &crate::theme::Theme, cx: &App) -> gpui::AnyElement {
    let rate = state::player(cx).read(cx).settings.speed;
    let snap = |f: f32| MIN_RATE + ((f as f64 * (MAX_RATE - MIN_RATE)) / 0.05).round() * 0.05;
    let shown = st.dragging().map(snap).unwrap_or(rate);
    let set = |r: f64, cx: &mut App| {
        state::player(cx).update(cx, |p, cx| p.set_speed(r, cx));
        cx.refresh_windows();
    };
    div()
        .w(px(264.))
        .pt(px(12.))
        .px(px(14.))
        .pb(px(10.))
        .rounded(px(14.))
        .bg(t.menu_bg)
        .border_1()
        .border_color(t.border_hi)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .text_size(px(13.))
                .text_color(t.text_2)
                .child("Playback speed")
                .child(div().text_color(t.text).font_weight(gpui::FontWeight::SEMIBOLD).child(fmt_rate(shown))),
        )
        .child(div().flex().child(slider(
            "speed-slider",
            ((rate - MIN_RATE) / (MAX_RATE - MIN_RATE)) as f32,
            st,
            t.fill,
            t.track,
            move |f, _, _, cx| set(snap(f), cx),
        )))
        .child(div().flex().mx(px(-4.)).children([0.5, 0.75, 1., 1.25, 1.5, 2.].into_iter().enumerate().map(|(i, p): (usize, f64)| {
            let on = (rate - p).abs() < 1e-3;
            let hover = t.hover;
            div()
                .id(("speed-preset", i))
                .flex_1()
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(if on { t.text } else { t.text_2 })
                .when(on, |d| d.bg(t.active).font_weight(gpui::FontWeight::SEMIBOLD))
                .when(!on, |d| d.hover(move |s| s.bg(hover)))
                .on_click(move |_, _, cx| set(p, cx))
                .child(fmt_rate(p))
        })))
        .into_any_element()
}

/// Sleep timer status for labels: "23 min", "After this song", or None when off.
fn sleep_label(p: &Player) -> Option<String> {
    match p.sleep? {
        crate::player::Sleep::EndOfSong => Some("After this song".into()),
        crate::player::Sleep::At(_) => {
            let left = p.sleep_left().unwrap_or(0.);
            Some(if left >= 60. { format!("{} min", (left / 60.).ceil() as u32) } else { format!("{} s", left.ceil() as u32) })
        }
    }
}

pub fn open_sleep_card(at: state::PopAt, cx: &mut App) {
    state::open_popover_at(at, Rc::new(|t: &crate::theme::Theme, cx: &App| sleep_card(t, cx)), cx);
}

/// Sleep timer choices (r12 card, 6px in -> r6 rows). Playback fades out over
/// the last seconds, then pauses.
fn sleep_card(t: &crate::theme::Theme, cx: &App) -> gpui::AnyElement {
    use crate::player::Sleep;
    let p = state::player(cx).read(cx);
    let status = sleep_label(p);
    let end_of_song = p.sleep == Some(Sleep::EndOfSong);
    let hover = t.hover;
    let set = |s: Option<Sleep>, cx: &mut App| {
        state::player(cx).update(cx, |p, cx| p.set_sleep(s, cx));
        state::close_popover(cx);
        cx.refresh_windows();
    };
    let row = |id: &'static str, label: &str, on: bool| {
        div()
            .id(id)
            .h(px(34.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .text_size(px(14.))
            .child(div().flex_1().child(label.to_string()))
            .when(on, |d| d.child(icon("check", 15., t.accent)))
    };
    let mut col =
        div().w(px(220.)).p(px(6.)).rounded(px(12.)).bg(t.menu_bg).border_1().border_color(t.border_hi).shadow_lg().flex().flex_col().child(
            div()
                .px(px(10.))
                .pt(px(6.))
                .pb(px(8.))
                .flex()
                .justify_between()
                .text_size(px(13.))
                .text_color(t.text_2)
                .child("Sleep timer")
                .child(div().text_color(if status.is_some() { t.accent } else { t.text_3 }).child(status.clone().unwrap_or_else(|| "Off".into()))),
        );
    for (k, (label, mins)) in
        [("15 minutes", 15u64), ("30 minutes", 30), ("45 minutes", 45), ("1 hour", 60), ("2 hours", 120)].into_iter().enumerate()
    {
        const IDS: [&str; 5] = ["sleep-15", "sleep-30", "sleep-45", "sleep-60", "sleep-120"];
        col = col.child(
            row(IDS[k], label, false)
                .on_click(move |_, _, cx| set(Some(Sleep::At(std::time::Instant::now() + std::time::Duration::from_secs(mins * 60))), cx)),
        );
    }
    col = col.child(row("sleep-end", "End of this song", end_of_song).on_click(move |_, _, cx| set(Some(Sleep::EndOfSong), cx)));
    if status.is_some() {
        col = col
            .child(div().h(px(1.)).my(px(5.)).mx(px(6.)).bg(t.line))
            .child(row("sleep-off", "Turn off", false).on_click(move |_, _, cx| set(None, cx)));
    }
    col.into_any_element()
}

/// What the "more" card holds: whatever the player bar had no room for.
#[derive(Clone, Copy)]
struct Hidden {
    /// mini player: volume, shuffle, repeat, favourite and the queue too
    tiny: bool,
    /// the lyrics button
    lyrics: bool,
}

fn open_more_card(at: state::PopAt, hidden: Hidden, cx: &mut App) {
    let vol = SliderState::default();
    state::open_popover_at(at, std::rc::Rc::new(move |t: &crate::theme::Theme, cx: &App| more_card(at, hidden, &vol, t, cx)), cx);
}

/// The overflow card: everything the narrow player bar dropped, as menu rows
/// (r12 card, 6px in -> r6 rows, like menus). Speed and quality open their own
/// cards in the same spot.
fn more_card(at: state::PopAt, hidden: Hidden, vol: &SliderState, t: &crate::theme::Theme, cx: &App) -> gpui::AnyElement {
    let p = state::player(cx).read(cx);
    let (volume, muted, shuffle, repeat, speed) = (p.volume, p.muted, p.shuffle, p.repeat, p.settings.speed);
    let radio = p.radio.is_some();
    let song = p.current().cloned().filter(|_| !radio);
    let badge = song.as_ref().map(|s| crate::ui::quality::song_badge(s, p.stream.as_ref()));
    let hover = t.hover;
    let row = |id: &'static str, icon_name: &str, on: bool, label: String, value: Option<(String, bool)>, chevron: bool| {
        div()
            .id(id)
            .h(px(36.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(11.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .text_size(px(14.))
            .child(icon(icon_name, 17., if on { t.accent } else { t.text_2 }))
            .child(div().flex_1().child(label))
            .when_some(value, |d, (v, on)| d.child(div().text_size(px(13.)).text_color(if on { t.accent } else { t.text_2 }).child(v)))
            .when(chevron, |d| d.child(icon("chevron-right", 14., t.text_3)))
    };
    let sep = || div().h(px(1.)).my(px(5.)).mx(px(6.)).bg(t.line);
    let refresh = |cx: &mut App| cx.refresh_windows();
    let mut col = div().w(px(264.)).p(px(6.)).rounded(px(12.)).bg(t.menu_bg).border_1().border_color(t.border_hi).shadow_lg().flex().flex_col();
    if hidden.tiny {
        let shown = vol.dragging().unwrap_or(if muted { 0. } else { volume });
        col = col
            .child(
                div()
                    .h(px(40.))
                    .pl(px(2.))
                    .pr(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon_btn("more-mute", volume_icon(volume, muted), 17., if muted { t.accent } else { t.text_2 }, t, move |_, _, cx| {
                        state::player(cx).update(cx, |p, cx| p.toggle_mute(cx));
                        refresh(cx);
                    }))
                    .child(div().flex_1().flex().child(slider(
                        "more-vol",
                        if muted { 0. } else { volume },
                        vol,
                        t.fill,
                        t.track,
                        move |f, _, _, cx| {
                            state::player(cx).update(cx, |p, cx| p.set_volume(f, cx));
                            refresh(cx);
                        },
                    )))
                    .child(
                        div().w(px(36.)).text_right().text_size(px(12.5)).text_color(t.text_2).child(format!("{}%", (shown * 100.).round() as u32)),
                    ),
            )
            .child(sep());
        if !radio {
            let rep = match repeat {
                Repeat::Off => "Off",
                Repeat::All => "All",
                Repeat::One => "One",
            };
            col = col
                .child(
                    row("more-shuffle", "shuffle", shuffle, "Shuffle".into(), Some((if shuffle { "On" } else { "Off" }.into(), shuffle)), false)
                        .on_click(move |_, _, cx| {
                            state::player(cx).update(cx, |p, cx| p.toggle_shuffle(cx));
                            refresh(cx);
                        }),
                )
                .child(
                    row(
                        "more-repeat",
                        if repeat == Repeat::One { "repeat-one" } else { "repeat" },
                        repeat != Repeat::Off,
                        "Repeat".into(),
                        Some((rep.into(), repeat != Repeat::Off)),
                        false,
                    )
                    .on_click(move |_, _, cx| {
                        state::player(cx).update(cx, |p, cx| p.cycle_repeat(cx));
                        refresh(cx);
                    }),
                );
        }
        if let Some(s) = &song {
            let starred = state::starred(&s.id, &s.starred, cx);
            let id = s.id.clone();
            col = col.child(
                row(
                    "more-fav",
                    if starred { "heart-fill" } else { "heart" },
                    starred,
                    if starred { "Favourited" } else { "Favourite" }.into(),
                    None,
                    false,
                )
                .on_click(move |_, _, cx| {
                    state::set_starred(id.clone(), !starred, cx);
                    refresh(cx);
                }),
            );
        }
        col = col.child(sep());
    }
    let sleep = sleep_label(p);
    let speed_on = (speed - 1.).abs() > 1e-6;
    col = col.child(
        row("more-speed", "gauge", false, "Playback speed".into(), Some((fmt_rate(speed), speed_on)), true)
            .on_click(move |_, _, cx| open_speed_card(at, cx)),
    );
    if let Some(b) = badge {
        let d = b.clone();
        col = col.child(
            row("more-quality", if b.lossless { "lossless" } else { "lossy" }, false, "Audio quality".into(), Some((b.kind.clone(), false)), true)
                .on_click(move |_, _, cx| {
                    let d = d.clone();
                    state::open_popover_at(at, std::rc::Rc::new(move |t: &crate::theme::Theme, _: &App| crate::ui::quality::card(&d, t)), cx);
                }),
        );
    }
    col = col.child(row("more-device", "monitor", false, "Output device".into(), None, true).on_click(|ev, _, cx| {
        state::close_popover(cx);
        device_menu(ev.position(), cx);
    }));
    col = col.child(
        row(
            "more-sleep",
            "moon",
            sleep.is_some(),
            "Sleep timer".into(),
            Some((sleep.clone().unwrap_or_else(|| "Off".into()), sleep.is_some())),
            true,
        )
        .on_click(move |_, _, cx| open_sleep_card(at, cx)),
    );
    col = col.child(row("more-mini", "expand", false, "Mini player".into(), Some(("Ctrl M".into(), false)), false).on_click(|_, _, cx| {
        state::close_popover(cx);
        crate::windows::toggle_mini(cx)
    }));
    if hidden.lyrics || hidden.tiny {
        col = col.child(row("more-lyrics", "lyrics", false, "Lyrics".into(), None, false).on_click(|_, _, cx| {
            state::close_popover(cx);
            crate::ui::shell::open_now_playing(crate::ui::now_playing::NpTab::Lyrics, cx)
        }));
    }
    if hidden.tiny {
        col = col.child(row("more-queue", "queue", false, "Up next".into(), None, false).on_click(|_, _, cx| {
            state::close_popover(cx);
            crate::ui::shell::open_now_playing(crate::ui::now_playing::NpTab::Queue, cx)
        }));
    }
    col.into_any_element()
}

/// The "more" button that opens `more_card` right above itself.
fn more_btn(id: &'static str, hidden: Hidden, t: &crate::theme::Theme) -> gpui::Stateful<gpui::Div> {
    let at = BoundsCell::default();
    icon_btn(id, "more", 18., t.text_2, t, |_, _, cx| cx.stop_propagation()).relative().child(probe(at.clone())).on_mouse_down(
        gpui::MouseButton::Left,
        move |_, _, cx| {
            cx.stop_propagation();
            if let Some(b) = at.get() {
                open_more_card(state::PopAt::Above(b), hidden, cx);
            }
        },
    )
}

pub struct PlayerBar {
    seek: SliderState,
}

impl PlayerBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = state::player(cx);
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        Self { seek: SliderState::default() }
    }
}

impl Render for PlayerBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // narrow windows: smaller side columns, fewer extras; tiny windows get a
        // mini player (tap it for Now Playing)
        let vw = f32::from(window.viewport_size().width);
        let tiny = vw < 640.;
        let small = vw < 820.;
        let compact = vw < 1000.;
        let t = theme(cx);
        let player = state::player(cx);
        let p: &Player = player.read(cx);
        let song = p.current().cloned();
        let has = song.is_some();
        let dur = p.duration;
        let pos = p.live_position();
        let shown_pos = self.seek.dragging().map(|f| f as f64 * dur).unwrap_or(pos);
        let (playing, shuffle, repeat, volume, muted) = (p.playing, p.shuffle, p.repeat, p.volume, p.muted);
        let radio = p.radio.clone();
        let badge = p.current().map(|s| crate::ui::quality::song_badge(s, p.stream.as_ref()));
        let speed = p.settings.speed;
        let sleeping = p.sleep.is_some();
        // a playing radio station replaces the song on the left
        let song = if radio.is_some() { None } else { song };

        if tiny {
            return self.mini(song, radio.clone(), playing, pos, dur, &t, cx);
        }

        let np = div()
            .w(px(if small {
                190.
            } else if compact {
                220.
            } else {
                300.
            }))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
            .when_some(song.clone(), |d, s| {
                let album2 = s.album_id.clone();
                d.child(
                    div()
                        .id("np-cover")
                        .group("np-cover")
                        .relative()
                        .size(px(52.))
                        .flex_none()
                        .rounded(px(4.))
                        .overflow_hidden()
                        .cursor_pointer()
                        .tooltip(crate::ui::kit::tip("Now playing", Some("F")))
                        // the cover opens the big Now Playing view; the title opens the album
                        .on_click(|_, _, cx| crate::ui::shell::open_now_playing(crate::ui::now_playing::NpTab::Lyrics, cx))
                        .child(cover(s.cover_art.as_deref(), 120, 4., cx))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .invisible()
                                .bg(gpui::black().opacity(0.45))
                                .group_hover("np-cover", |s| s.visible())
                                .child(icon("expand", 20., gpui::white())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .min_w_0()
                        .child(
                            // the heart sits right after the title, so it belongs to the song
                            div()
                                .max_w_full()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .id("np-title")
                                        .min_w_0()
                                        .text_size(px(14.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .truncate()
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .on_click(move |_, _, cx| {
                                            if let Some(a) = &album2 {
                                                state::navigate(Route::Album(a.clone()), cx)
                                            }
                                        })
                                        .child(s.title.clone()),
                                )
                                .child({
                                    let starred = state::starred(&s.id, &s.starred, cx);
                                    let id = s.id.clone();
                                    icon_btn(
                                        "np-heart",
                                        if starred { "heart-fill" } else { "heart" },
                                        15.,
                                        if starred { t.accent } else { t.text_2 },
                                        &t,
                                        move |_, _, cx| state::set_starred(id.clone(), !starred, cx),
                                    )
                                    .size(px(26.))
                                }),
                        )
                        .child(crate::ui::kit::artist_links("np-artist", &s, 13., t.text_2)),
                )
            })
            .when_some(radio.clone(), |d, r| {
                d.child(
                    div()
                        .size(px(52.))
                        .flex_none()
                        .rounded(px(4.))
                        .bg(t.panel_2)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("radio", 24., t.text_2)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().text_size(px(14.5)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(r.name.clone()))
                        .child(div().text_size(px(13.)).text_color(t.text_2).child("Internet radio · live")),
                )
            })
            .when(!has && radio.is_none(), |d| d.child(div().text_color(t.text_3).text_size(px(14.)).child("Nothing playing")));

        let ctl = |id: &'static str, name: &'static str, on: bool, f: fn(&mut Player, &mut Context<Player>)| {
            icon_btn(id, name, 18., if on { t.accent } else { t.text_2 }, &t, move |_, _, cx| state::player(cx).update(cx, |p, cx| f(p, cx)))
        };
        let (pbg, pfg) = (t.primary_bg, t.primary_fg);
        let play = div()
            .id("play")
            .tooltip(crate::ui::kit::tip(if playing { "Pause" } else { "Play" }, Some("Space")))
            .size(px(40.))
            .rounded_full()
            .bg(pbg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .child(crate::ui::kit::swap_icon("pb-play", if playing { "pause" } else { "play" }, 18., pfg))
            .on_click(|_, _, cx| state::player(cx).update(cx, |p, cx| p.toggle(cx)));

        let seek_frac = if dur > 0. { (pos / dur) as f32 } else { 0. };
        self.seek.set_tip_secs(Some(dur));
        let center = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(ctl("shuffle", "shuffle", shuffle, Player::toggle_shuffle))
                    .child(ctl("prev", "prev", false, Player::prev))
                    .child(play)
                    .child(ctl("next", "next", false, Player::next))
                    .child(ctl("repeat", if repeat == Repeat::One { "repeat-one" } else { "repeat" }, repeat != Repeat::Off, Player::cycle_repeat)),
            )
            .when(radio.is_some(), |d| {
                d.child(
                    div()
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.accent)
                        .child(div().size(px(6.)).rounded_full().bg(t.accent))
                        .child("LIVE"),
                )
            })
            .when(radio.is_none(), |d| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(560.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(12.))
                        .text_color(t.text_2)
                        .child(div().w(px(40.)).text_right().child(fmt_time(shown_pos)))
                        .child(slider("seek", seek_frac, &self.seek, t.fill, t.track, move |f, done, _, cx| {
                            if done {
                                state::player(cx).update(cx, |p, cx| p.seek(f as f64 * p.duration, cx));
                            }
                        }))
                        .child(div().w(px(40.)).child(fmt_time(dur))),
                )
            });

        let (speed_at, vol_at, sleep_at) = (BoundsCell::default(), BoundsCell::default(), BoundsCell::default());
        let right = div()
            .w(px(if small {
                118.
            } else if compact {
                160.
            } else {
                372.
            }))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .when(!compact && radio.is_none(), |d| d.child(crate::ui::quality::badge("pb-quality", badge.clone(), false, cx)))
            .when(!compact, |d| {
                d.child(
                    div()
                        .id("pb-speed")
                        .tooltip(crate::ui::kit::tip("Playback speed", Some("[ ]")))
                        .relative()
                        .child(probe(speed_at.clone()))
                        .h(px(30.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(if (speed - 1.).abs() > 1e-6 { t.text } else { t.text_2 })
                        .child(if (speed - 1.).abs() > 1e-6 { fmt_rate(speed) } else { String::new() })
                        .when((speed - 1.).abs() <= 1e-6, |d| d.child(icon("gauge", 18., t.text_2)))
                        // scroll to nudge, double-click to reset
                        .on_scroll(|ev, _, cx| {
                            let up = ev.delta.pixel_delta(px(20.)).y > px(0.);
                            state::player(cx).update(cx, |p, cx| {
                                let s = p.settings.speed + if up { 0.05 } else { -0.05 };
                                p.set_speed(s, cx)
                            });
                            cx.refresh_windows();
                        })
                        .on_click(|ev, _, cx| {
                            if ev.click_count() >= 2 {
                                state::player(cx).update(cx, |p, cx| p.set_speed(1., cx));
                                cx.refresh_windows();
                            }
                        })
                        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            if let Some(b) = speed_at.get() {
                                open_speed_card(state::PopAt::Above(b), cx);
                            }
                        }),
                )
            })
            .when(!compact, |d| {
                d.child(
                    icon_btn("pb-sleep", "moon", 18., if sleeping { t.accent } else { t.text_2 }, &t, |_, _, _| {})
                        .relative()
                        .child(probe(sleep_at.clone()))
                        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            if let Some(b) = sleep_at.get() {
                                open_sleep_card(state::PopAt::Above(b), cx);
                            }
                        }),
                )
                .child(icon_btn("pb-device", "monitor", 18., t.text_2, &t, |_, _, _| {}).on_mouse_down(
                    gpui::MouseButton::Left,
                    |ev, _, cx| {
                        cx.stop_propagation();
                        let at = ev.position;
                        device_menu(at, cx);
                    },
                ))
            })
            .when(!small, |d| {
                d.child(icon_btn("pb-lyrics", "lyrics", 18., t.text_2, &t, |_, _, cx| {
                    crate::ui::shell::open_now_playing(crate::ui::now_playing::NpTab::Lyrics, cx)
                }))
            })
            .child({
                let open = cx.global::<crate::state::AppState>().queue_open;
                icon_btn("pb-queue", "queue", 18., if open { t.accent } else { t.text_2 }, &t, |_, window, cx| {
                    crate::ui::shell::toggle_queue(window, cx)
                })
            })
            .child(
                icon_btn("pb-volume", volume_icon(volume, muted), 18., if muted { t.accent } else { t.text_2 }, &t, |_, _, _| {})
                    .relative()
                    .child(probe(vol_at.clone()))
                    // scroll to nudge, click for the slider
                    .on_scroll(|ev, _, cx| {
                        let up = ev.delta.pixel_delta(px(20.)).y > px(0.);
                        state::player(cx).update(cx, |p, cx| {
                            let v = (p.volume + if up { 0.05 } else { -0.05 }).clamp(0., 1.);
                            p.set_volume(v, cx)
                        });
                        cx.refresh_windows();
                    })
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        if let Some(b) = vol_at.get() {
                            open_volume_card(state::PopAt::Above(b), cx);
                        }
                    }),
            )
            // no room for speed, quality, output (and lyrics): they move into "more"
            .when(compact, |d| d.child(more_btn("pb-more", Hidden { tiny: false, lyrics: small }, &t)));

        div()
            .h(px(76.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(16.))
            .px(px(14.))
            .rounded(px(16.))
            .bg(t.panel)
            .border_1()
            .border_color(t.border)
            .child(np)
            .child(center)
            .child(right)
            .into_any_element()
    }
}

impl PlayerBar {
    /// The mini player for tiny windows: cover, title, prev/play/next and a
    /// progress line; tapping it opens Now Playing.
    #[allow(clippy::too_many_arguments)]
    fn mini(
        &self,
        song: Option<crate::api::Song>,
        radio: Option<crate::api::RadioStation>,
        playing: bool,
        pos: f64,
        dur: f64,
        t: &crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let frac = if dur > 0. { (pos / dur).clamp(0., 1.) as f32 } else { 0. };
        let (title, sub): (String, gpui::AnyElement) = match (&song, &radio) {
            (Some(s), _) => (s.title.clone(), crate::ui::kit::artist_links("mini-artist", s, 12.5, t.text_2)),
            (None, Some(r)) => (r.name.clone(), div().text_size(px(12.5)).text_color(t.text_2).child("Live radio").into_any_element()),
            _ => ("Nothing playing".into(), div().into_any_element()),
        };
        let btn = |id: &'static str, name: &'static str, f: fn(&mut Player, &mut Context<Player>)| {
            icon_btn(id, name, 18., t.text, t, move |_, _, cx| {
                cx.stop_propagation();
                state::player(cx).update(cx, |p, cx| f(p, cx))
            })
        };
        let (pbg, pfg) = (t.primary_bg, t.primary_fg);
        // r14 bar, cover 10px in -> r4
        div()
            .id("mini-player")
            .relative()
            .h(px(64.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(10.))
            .pr(px(6.))
            .rounded(px(14.))
            .bg(t.panel)
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .cursor_pointer()
            .on_click(|_, _, cx| crate::ui::shell::open_now_playing(crate::ui::now_playing::NpTab::Playing, cx))
            .child(match (&song, &radio) {
                (Some(s), _) => div().size(px(44.)).flex_none().child(cover(s.cover_art.as_deref(), 100, 4., cx)).into_any_element(),
                _ => div()
                    .size(px(44.))
                    .flex_none()
                    .rounded(px(4.))
                    .bg(t.panel_2)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(if radio.is_some() { "radio" } else { "music" }, 20., t.text_3))
                    .into_any_element(),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(crate::ui::kit::title_link(
                        "mini-title",
                        song.as_ref().and_then(|s| s.album_id.as_deref()),
                        div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).truncate().child(title),
                    ))
                    .child(sub),
            )
            .when(radio.is_none(), |d| d.child(btn("mini-prev", "prev", Player::prev)))
            .child(
                div()
                    .id("mini-play")
                    .size(px(38.))
                    .flex_none()
                    .rounded_full()
                    .bg(pbg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(crate::ui::kit::swap_icon("pb-play", if playing { "pause" } else { "play" }, 17., pfg))
                    .on_click(|_, _, cx| {
                        cx.stop_propagation();
                        state::player(cx).update(cx, |p, cx| p.toggle(cx))
                    }),
            )
            .when(radio.is_none(), |d| d.child(btn("mini-next", "next", Player::next)))
            .child(more_btn("mini-more", Hidden { tiny: true, lyrics: true }, t))
            .when(radio.is_none(), |d| d.child(div().absolute().left_0().bottom_0().h(px(2.)).w(gpui::relative(frac)).bg(t.fill.opacity(0.7))))
            .into_any_element()
    }
}
